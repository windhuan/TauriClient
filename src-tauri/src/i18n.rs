use serde::Serialize;

/// 本地页面通过 `window.T` 使用同一份文案。
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Text {
    /// 传给浏览器内核的语言标识。
    pub locale: &'static str,
    pub loading: &'static str,
    pub cannot_connect: &'static str,
    pub change_address_hint: &'static str,
    pub server_address: &'static str,
    pub invalid_address: &'static str,
    pub restart_notice: &'static str,
    pub ok: &'static str,
    pub cancel: &'static str,
    pub confirm_close: &'static str,
    pub select_port: &'static str,
    pub no_port: &'static str,
    pub config_error: &'static str,
    pub webview_missing: &'static str,
    pub delete: &'static str,
    pub find: &'static str,
    pub previous: &'static str,
    pub next: &'static str,
}

const ZH: Text = Text {
    locale: "zh-CN",
    loading: "正在连接…",
    cannot_connect: "无法连接",
    change_address_hint: "按 Ctrl+P 修改服务器地址",
    server_address: "服务器地址",
    invalid_address: "地址无效",
    restart_notice: "保存后客户端会重启，其他窗口也会重新加载",
    ok: "确定",
    cancel: "取消",
    confirm_close: "确定要关闭吗？",
    select_port: "选择串口",
    no_port: "没有可用的串口",
    config_error: "config.json 有误，客户端无法启动",
    webview_missing: "系统没有安装 WebView2，客户端无法启动。\n\nWindows 7 / 8.1：请安装 109 版，更新的版本不支持。\nWindows 10 / 11：请安装最新版。\n\nhttps://developer.microsoft.com/microsoft-edge/webview2/",
    delete: "删除",
    find: "查找",
    previous: "上一个",
    next: "下一个",
};

const EN: Text = Text {
    locale: "en-US",
    loading: "Connecting…",
    cannot_connect: "Can't connect",
    change_address_hint: "Press Ctrl+P to change the server address",
    server_address: "Server address",
    invalid_address: "Invalid address",
    restart_notice: "Saving restarts the client and reloads the other windows",
    ok: "OK",
    cancel: "Cancel",
    confirm_close: "Are you sure you want to close?",
    select_port: "Select a serial port",
    no_port: "No serial port available",
    config_error: "config.json is invalid, the client cannot start",
    webview_missing: "WebView2 is not installed, the client cannot start.\n\nWindows 7 / 8.1: install version 109, newer versions are not supported.\nWindows 10 / 11: install the latest version.\n\nhttps://developer.microsoft.com/microsoft-edge/webview2/",
    delete: "Delete",
    find: "Find",
    previous: "Previous",
    next: "Next",
};

const RU: Text = Text {
    locale: "ru-RU",
    loading: "Подключение…",
    cannot_connect: "Не удаётся подключиться к",
    change_address_hint: "Нажмите Ctrl+P, чтобы изменить адрес сервера",
    server_address: "Адрес сервера",
    invalid_address: "Недопустимый адрес",
    restart_notice: "После сохранения приложение перезапустится, другие окна обновятся",
    ok: "ОК",
    cancel: "Отмена",
    confirm_close: "Вы уверены, что хотите закрыть?",
    select_port: "Выберите последовательный порт",
    no_port: "Нет доступных последовательных портов",
    config_error: "Ошибка в config.json, запуск невозможен",
    webview_missing: "Компонент WebView2 не установлен, запуск невозможен.\n\nWindows 7 / 8.1: установите версию 109, более новые не поддерживаются.\nWindows 10 / 11: установите последнюю версию.\n\nhttps://developer.microsoft.com/microsoft-edge/webview2/",
    delete: "Удалить",
    find: "Найти",
    previous: "Назад",
    next: "Далее",
};

pub fn resolve(configured: Option<&str>) -> &'static Text {
    let tag = configured
        .map(str::to_string)
        .or_else(sys_locale::get_locale)
        .unwrap_or_default()
        .to_ascii_lowercase();
    match tag.get(..2) {
        Some("zh") => &ZH,
        Some("ru") => &RU,
        _ => &EN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_language_by_prefix() {
        let locale = |tag| resolve(Some(tag)).locale;
        assert_eq!(locale("zh_CN"), "zh-CN");
        assert_eq!(locale("RU"), "ru-RU");
        assert_eq!(locale("de"), "en-US");
        assert_eq!(locale("中文"), "en-US");
    }
}
