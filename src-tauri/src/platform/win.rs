use crate::{config, i18n::Text, log, App};
use std::{
    ffi::c_void,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
    sync::OnceLock,
};
use tauri::{Manager, WebviewWindow};
use webview2_com::{
    take_pwstr, ContainsFullScreenElementChangedEventHandler, ContextMenuRequestedEventHandler,
    CustomItemSelectedEventHandler, ExecuteScriptCompletedHandler,
    Microsoft::Web::WebView2::Win32::*, NavigationCompletedEventHandler,
    PermissionRequestedEventHandler, WindowCloseRequestedEventHandler,
};
use windows::{
    core::{w, Interface, BOOL, HSTRING, PCWSTR, PWSTR},
    Win32::{
        Foundation::{
            ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES, HANDLE, HWND,
        },
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
                SetInformationJobObject, TerminateJobObject, JOBOBJECT_BASIC_LIMIT_INFORMATION,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            },
            Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED},
            Registry::{RegDeleteKeyValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ},
            Threading::{
                CreateProcessW, ResumeThread, TerminateProcess, WaitForSingleObject,
                CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW, CREATE_SUSPENDED, INFINITE,
                PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, STARTF_USESHOWWINDOW, STARTUPINFOW,
            },
        },
        UI::{
            Input::KeyboardAndMouse::EnableWindow,
            Shell::{IsUserAnAdmin, ShellExecuteW},
            WindowsAndMessaging::{
                MessageBoxW, SetWindowLongPtrW, GWLP_HWNDPARENT, MB_ICONERROR, SW_HIDE,
                SW_SHOWNORMAL,
            },
        },
    },
};

const ELEVATED: &str = "--elevated";

/// 需要提权且已成功启动新进程时返回 `true`。用户拒绝 UAC 时继续以普通权限运行。
pub fn relaunch_elevated() -> bool {
    if unsafe { IsUserAnAdmin() }.as_bool() || std::env::args().any(|a| a == ELEVATED) {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let args: Vec<String> = std::iter::once(ELEVATED.to_string())
        .chain(crate::launch::args().into_iter().skip(1))
        .map(|arg| quote(&arg))
        .collect();
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("runas"),
            &HSTRING::from(exe.as_path()),
            &HSTRING::from(args.join(" ")),
            &HSTRING::from(config::program_dir().as_path()),
            SW_SHOWNORMAL,
        )
    };
    let started = result.0 as isize > 32;
    if !started {
        log::error("runasAdmin: elevation was refused");
    }
    started
}

pub fn prepare(_locale: &str) {
    // 阻止系统挂起，不阻止关屏；状态随主线程结束而解除。
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
    // 可选：程序目录下放有固定版 WebView2 时优先使用。
    let runtime = config::program_dir().join("webview2");
    if runtime.join("msedgewebview2.exe").exists() {
        std::env::set_var("WEBVIEW2_BROWSER_EXECUTABLE_FOLDER", runtime);
    }
}

/// 系统没有 WebView2 时提示用户安装。须在 `prepare` 之后调用，否则找不到固定版。
pub fn webview_missing(text: &Text) -> bool {
    let Err(e) = tauri::webview_version() else {
        return false;
    };
    log::error(format!("WebView2: {e}"));
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(text.webview_missing),
            w!("WebClient"),
            MB_ICONERROR,
        )
    };
    true
}

pub fn set_auto_launch(name: &str, on: bool) -> Result<(), String> {
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    let name = HSTRING::from(name);
    let status = if on {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let value: Vec<u16> = format!("\"{}\"", exe.display())
            .encode_utf16()
            .chain([0])
            .collect();
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key,
                &name,
                REG_SZ.0,
                Some(value.as_ptr() as *const c_void),
                (value.len() * 2) as u32,
            )
        }
    } else {
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key, &name) }
    };
    if !on && status == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    status.ok().map_err(|e| e.to_string())
}

/// 随客户端退出而结束的后台程序。
pub struct Process(OwnedHandle);

impl Process {
    /// 标准库不能隐藏图形程序的窗口，因此直接调用系统接口。
    pub fn start(program: &Path, args: &[String], dir: &Path) -> io::Result<Self> {
        let mut command = format!("\"{}\"", program.display());
        for arg in args {
            command.push(' ');
            command.push_str(&quote(arg));
        }
        let mut command: Vec<u16> = command.encode_utf16().chain([0]).collect();
        let startup = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            dwFlags: STARTF_USESHOWWINDOW,
            wShowWindow: SW_HIDE.0 as u16,
            ..Default::default()
        };
        let mut info = PROCESS_INFORMATION::default();
        let mut create = |flags: PROCESS_CREATION_FLAGS| unsafe {
            CreateProcessW(
                &HSTRING::from(program),
                Some(PWSTR(command.as_mut_ptr())),
                None,
                None,
                false,
                // 先挂起，加入 Job 后再运行，它启动的子进程才会一并归入。
                CREATE_NO_WINDOW | CREATE_SUSPENDED | flags,
                None,
                &HSTRING::from(dir),
                &startup,
                &mut info,
            )
        };
        // Win7 的 Job 不能嵌套，需要先脱离客户端所在的 Job；不允许脱离时会拒绝访问。
        if let Err(e) = create(CREATE_BREAKAWAY_FROM_JOB) {
            if e.code() != ERROR_ACCESS_DENIED.to_hresult() {
                return Err(e.into());
            }
            create(PROCESS_CREATION_FLAGS(0))?;
        }
        let (process, thread) = unsafe {
            (
                Self(OwnedHandle::from_raw_handle(info.hProcess.0)),
                OwnedHandle::from_raw_handle(info.hThread.0),
            )
        };
        if let Some(job) = job() {
            if let Err(e) = unsafe { AssignProcessToJobObject(job, raw(&process.0)) } {
                log::error(format!("{}: job: {e}", program.display()));
            }
        }
        if unsafe { ResumeThread(raw(&thread)) } == u32::MAX {
            let e = io::Error::last_os_error();
            // 不能用 `stop`：它会结束整个 Job，连带其他服务。
            let _ = unsafe { TerminateProcess(raw(&process.0), 1) };
            return Err(e);
        }
        Ok(process)
    }

    pub fn wait(&self) {
        unsafe { WaitForSingleObject(raw(&self.0), INFINITE) };
    }

    /// 隐藏的程序收不到关闭消息，只能强制结束。
    /// 所有服务共用一个 Job，会一并结束，因此只在客户端退出时调用。
    pub fn stop(&self, _force: bool) {
        unsafe {
            if let Some(job) = job() {
                let _ = TerminateJobObject(job, 1);
            }
            // 没能加入 Job 时仍需单独结束。
            let _ = TerminateProcess(raw(&self.0), 1);
        }
    }
}

/// `name` 须为小写并带扩展名。
pub fn process_running(name: &str) -> io::Result<bool> {
    unsafe {
        let snapshot =
            OwnedHandle::from_raw_handle(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?.0);
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = Process32FirstW(raw(&snapshot), &mut entry);
        while found.is_ok() {
            let file = entry.szExeFile.split(|c| *c == 0).next().unwrap_or_default();
            // 已退出但句柄未关闭的进程没有线程，不算在运行。
            if entry.cntThreads > 0 && String::from_utf16_lossy(file).to_lowercase() == name {
                return Ok(true);
            }
            found = Process32NextW(raw(&snapshot), &mut entry);
        }
        match found {
            Err(e) if e.code() != ERROR_NO_MORE_FILES.to_hresult() => Err(e.into()),
            _ => Ok(false),
        }
    }
}

/// 按 C 运行库的规则转义，使含空格、引号的参数原样到达对方程序。
fn quote(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.into();
    }
    let mut out = String::from("\"");
    let mut slashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(slashes + 1));
                slashes = 0;
            }
            _ => slashes = 0,
        }
        out.push(c);
    }
    // 结尾的反斜杠要加倍，否则会转义掉收尾的引号。
    out.push_str(&"\\".repeat(slashes));
    out.push('"');
    out
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

/// 句柄保留到客户端结束时由系统关闭，因此客户端崩溃或被强制结束时，其中的进程也会结束。
fn job() -> Option<HANDLE> {
    static JOB: OnceLock<Option<OwnedHandle>> = OnceLock::new();
    JOB.get_or_init(|| {
        unsafe { create_job() }
            .map_err(|e| log::error(format!("job: {e}")))
            .ok()
    })
    .as_ref()
    .map(raw)
}

unsafe fn create_job() -> windows::core::Result<OwnedHandle> {
    let job = OwnedHandle::from_raw_handle(CreateJobObjectW(None, PCWSTR::null())?.0);
    let limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
        BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION {
            LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            ..Default::default()
        },
        ..Default::default()
    };
    SetInformationJobObject(
        raw(&job),
        JobObjectExtendedLimitInformation,
        &limits as *const _ as *const c_void,
        std::mem::size_of_val(&limits) as u32,
    )?;
    Ok(job)
}

pub fn setup(window: &WebviewWindow, app: &App) {
    let delete_label = app.text.delete;
    let handle = window.clone();
    let result = window.with_webview(move |webview| {
        let result = unsafe {
            webview.controller().CoreWebView2().and_then(|core| {
                allow_permissions(&core)?;
                close_with_page(&core, handle.clone())?;
                keep_kiosk_fullscreen(&core, handle)?;
                trim_context_menu(&core, &webview.environment(), delete_label)
            })
        };
        if let Err(e) = result {
            log::error(format!("webview setup: {e}"));
        }
    });
    if let Err(e) = result {
        log::error(format!("webview setup: {e}"));
    }
}

unsafe fn allow_permissions(core: &ICoreWebView2) -> windows::core::Result<()> {
    let handler = PermissionRequestedEventHandler::create(Box::new(|_, args| match args {
        Some(args) => args.SetState(COREWEBVIEW2_PERMISSION_STATE_ALLOW),
        None => Ok(()),
    }));
    core.add_PermissionRequested(&handler, &mut 0)
}

/// 网页调用 `window.close()` 时 wry 只销毁网页控件，窗口需要自行关闭。
unsafe fn close_with_page(
    core: &ICoreWebView2,
    window: WebviewWindow,
) -> windows::core::Result<()> {
    let handler = WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
        let _ = window.close();
        Ok(())
    }));
    core.add_WindowCloseRequested(&handler, &mut 0)
}

/// 网页退出元素全屏时，Tauri 会让窗口一起退出全屏；值守模式下需要恢复。
unsafe fn keep_kiosk_fullscreen(
    core: &ICoreWebView2,
    window: WebviewWindow,
) -> windows::core::Result<()> {
    let page = window.state::<crate::window::Windows>().page(window.label());
    if !page.is_some_and(|page| page.kiosk_mode) {
        return Ok(());
    }
    let handler = ContainsFullScreenElementChangedEventHandler::create(Box::new(move |core, _| {
        let Some(core) = core else { return Ok(()) };
        let mut on = BOOL::default();
        core.ContainsFullScreenElement(&mut on)?;
        if !on.as_bool() {
            // Tauri 的退出全屏消息是排队执行的；从其他线程发出，才能排在它后面。
            let window = window.clone();
            std::thread::spawn(move || {
                crate::window::set_fullscreen(window.app_handle(), window.label(), true)
            });
        }
        Ok(())
    }));
    core.add_ContainsFullScreenElementChanged(&handler, &mut 0)
}

/// 只在输入框或选中文字上显示菜单，且只保留编辑类条目。
unsafe fn trim_context_menu(
    core: &ICoreWebView2,
    environment: &ICoreWebView2Environment,
    delete_label: &str,
) -> windows::core::Result<()> {
    let delete = environment
        .cast::<ICoreWebView2Environment9>()?
        .CreateContextMenuItem(
            &HSTRING::from(delete_label),
            None,
            COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND,
        )?;
    let page = core.clone();
    delete.add_CustomItemSelected(
        &CustomItemSelectedEventHandler::create(Box::new(move |_, _| {
            // 焦点可能在同源 iframe 中，需要逐层找到实际的文档。
            page.ExecuteScript(
                w!("(d=>{while(d.activeElement?.contentDocument)d=d.activeElement.contentDocument;d.execCommand('delete')})(document)"),
                &ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(()))),
            )
        })),
        &mut 0,
    )?;

    let handler = ContextMenuRequestedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        let target = args.ContextMenuTarget()?;
        let (mut editable, mut selection) = (BOOL::default(), BOOL::default());
        target.IsEditable(&mut editable)?;
        target.HasSelection(&mut selection)?;
        if !editable.as_bool() && !selection.as_bool() {
            return args.SetHandled(true);
        }

        let items = args.MenuItems()?;
        let mut count = 0;
        items.Count(&mut count)?;
        let mut kept = 0;
        for index in (0..count).rev() {
            let mut name = PWSTR::null();
            items.GetValueAtIndex(index)?.Name(&mut name)?;
            match take_pwstr(name).as_str() {
                "cut" | "copy" | "paste" | "selectAll" => kept += 1,
                _ => items.RemoveValueAtIndex(index)?,
            }
        }
        delete.SetIsEnabled(editable.as_bool() && selection.as_bool())?;
        items.InsertValueAtIndex(kept, &delete)
    }));
    core.cast::<ICoreWebView2_11>()?
        .add_ContextMenuRequested(&handler, &mut 0)
}

pub fn watch_navigation(window: &WebviewWindow, callback: impl Fn(&str, bool) + Send + 'static) {
    let result = window.with_webview(move |webview| unsafe {
        let handler = NavigationCompletedEventHandler::create(Box::new(move |core, args| {
            let (Some(core), Some(args)) = (core, args) else {
                return Ok(());
            };
            let mut success = BOOL::default();
            args.IsSuccess(&mut success)?;
            let mut status = COREWEBVIEW2_WEB_ERROR_STATUS::default();
            args.WebErrorStatus(&mut status)?;
            if status == COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED {
                return Ok(());
            }
            let mut source = PWSTR::null();
            core.Source(&mut source)?;
            // HTTP 4xx/5xx 也会报告失败，但状态为 UNKNOWN；此时服务器已响应，不应重试。
            let ok = success.as_bool() || status == COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN;
            callback(&take_pwstr(source), ok);
            Ok(())
        }));
        let _ = webview
            .controller()
            .CoreWebView2()
            .and_then(|core| core.add_NavigationCompleted(&handler, &mut 0));
    });
    if let Err(e) = result {
        log::error(format!("watch navigation: {e}"));
    }
}

fn hwnd(window: &WebviewWindow) -> Option<HWND> {
    window.hwnd().ok().map(|h| HWND(h.0))
}

pub fn set_owner(child: &WebviewWindow, parent: &WebviewWindow) {
    if let (Some(child), Some(parent)) = (hwnd(child), hwnd(parent)) {
        unsafe { SetWindowLongPtrW(child, GWLP_HWNDPARENT, parent.0 as isize) };
    }
}

pub fn block(parent: &WebviewWindow, _child: Option<&WebviewWindow>, on: bool) {
    if let Some(parent) = hwnd(parent) {
        let _ = unsafe { EnableWindow(parent, !on) };
    }
}

#[cfg(test)]
mod tests {
    use super::quote;

    #[test]
    fn quotes_arguments() {
        assert_eq!(quote("--debug"), "--debug");
        assert_eq!(quote(r"C:\a\"), r"C:\a\");
        assert_eq!(quote(""), r#""""#);
        assert_eq!(quote(r"D:\my logs\"), r#""D:\my logs\\""#);
        assert_eq!(quote(r#"a\"b"#), r#""a\\\"b""#);
    }
}
