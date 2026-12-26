use crate::window::{self, Windows};
use serde::{Deserialize, Serialize};
use serialport::{
    DataBits, FlowControl, Parity, SerialPort, SerialPortInfo, SerialPortType, StopBits,
};
use std::{
    collections::HashMap,
    io::{ErrorKind, Read, Write},
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use tauri::{
    async_runtime::spawn_blocking, ipc::Response, AppHandle, Manager, State, WebviewWindow,
};
use tokio::sync::oneshot;

/// 字段名和十进制字符串格式沿用 Electron 的 `select-serial-port`。
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PortInfo {
    port_id: String,
    port_name: String,
    display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    vendor_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    product_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    serial_number: Option<String>,
}

impl From<SerialPortInfo> for PortInfo {
    fn from(port: SerialPortInfo) -> Self {
        let mut info = Self {
            port_id: port.port_name.clone(),
            display_name: port.port_name.clone(),
            port_name: port.port_name,
            vendor_id: None,
            product_id: None,
            serial_number: None,
        };
        if let SerialPortType::UsbPort(usb) = port.port_type {
            info.vendor_id = Some(usb.vid.to_string());
            info.product_id = Some(usb.pid.to_string());
            info.serial_number = usb.serial_number;
            if let Some(product) = usb.product {
                info.display_name = product;
            }
        }
        info
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenOptions {
    baud_rate: u32,
    data_bits: u8,
    stop_bits: u8,
    parity: String,
    flow_control: String,
}

struct OpenPort {
    owner: String,
    reader: Mutex<Box<dyn SerialPort>>,
    writer: Mutex<Box<dyn SerialPort>>,
    closed: AtomicBool,
}

impl OpenPort {
    /// 等到有数据才返回；串口关闭后返回空内容。
    fn read(&self) -> Result<Vec<u8>, String> {
        while !self.closed.load(Ordering::SeqCst) {
            let mut reader = self.reader.lock().unwrap();
            // Windows 上阻塞读会挡住写入，因此只读取已经到达的数据。
            let available = reader.bytes_to_read().map_err(|e| e.to_string())? as usize;
            if available > 0 {
                let mut buffer = vec![0; available.min(64 * 1024)];
                match reader.read(&mut buffer) {
                    Ok(n) if n > 0 => {
                        buffer.truncate(n);
                        return Ok(buffer);
                    }
                    Err(e) if !retryable(e.kind()) => return Err(e.to_string()),
                    _ => {}
                }
            }
            drop(reader);
            thread::sleep(Duration::from_millis(5));
        }
        Ok(Vec::new())
    }

    fn write(&self, data: &[u8]) -> Result<(), String> {
        let mut rest = data;
        while !rest.is_empty() {
            if self.closed.load(Ordering::SeqCst) {
                return Err("port is closed".into());
            }
            let chunk = &rest[..rest.len().min(256)];
            match self.writer.lock().unwrap().write(chunk) {
                Ok(n) => rest = &rest[n..],
                Err(e) if retryable(e.kind()) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(())
    }
}

struct Choice {
    ports: Vec<PortInfo>,
    reply: oneshot::Sender<Option<String>>,
}

#[derive(Default)]
pub struct Serial {
    open: Mutex<HashMap<u32, Arc<OpenPort>>>,
    next_id: AtomicU32,
    choices: Mutex<HashMap<String, Choice>>,
}

impl Serial {
    fn get(&self, id: u32, owner: &str) -> Result<Arc<OpenPort>, String> {
        self.open
            .lock()
            .unwrap()
            .get(&id)
            .filter(|p| p.owner == owner)
            .cloned()
            .ok_or_else(|| "port is closed".into())
    }
}

fn list() -> Result<Vec<PortInfo>, String> {
    let ports = serialport::available_ports().map_err(|e| e.to_string())?;
    Ok(ports
        .into_iter()
        // macOS 每个设备同时有 tty 和 cu 两个节点，只保留 cu。
        .filter(|p| !p.port_name.starts_with("/dev/tty.") || cfg!(not(target_os = "macos")))
        .filter(|p| !is_phantom(&p.port_name))
        .map(PortInfo::from)
        .collect())
}

/// Linux 内核会预留一批并不存在的 ttyS 端口，其类型为 0（与 Chromium 的判断一致）。
fn is_phantom(port: &str) -> bool {
    port.strip_prefix("/dev/ttyS").is_some_and(|n| {
        std::fs::read_to_string(format!("/sys/class/tty/ttyS{n}/type"))
            .is_ok_and(|kind| kind.trim() == "0")
    })
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    spawn_blocking(f).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn serial_list() -> Result<Vec<PortInfo>, String> {
    blocking(list).await
}

/// 弹出选择框，返回所选串口的 `portId`；取消时返回 `null`。
#[tauri::command]
pub async fn serial_choose(
    app: AppHandle,
    window: WebviewWindow,
    target: String,
    allowed: Vec<String>,
) -> Result<Option<String>, String> {
    let window = window::caller(&window, &target);
    let mut ports = blocking(list).await?;
    ports.retain(|p| allowed.contains(&p.port_id));
    let label = app.state::<Windows>().next_label("serial");
    let (reply, answer) = oneshot::channel();
    app.state::<Serial>()
        .choices
        .lock()
        .unwrap()
        .insert(label.clone(), Choice { ports, reply });
    if let Err(e) = window::open_dialog(
        &app,
        &label,
        "serial.html",
        (420.0, 170.0),
        window.label(),
        true,
    ) {
        app.state::<Serial>().choices.lock().unwrap().remove(&label);
        return Err(e.to_string());
    }
    // 直接关闭选择框会丢弃 reply，等同于取消。
    Ok(answer.await.unwrap_or(None))
}

#[tauri::command]
pub fn serial_choices(window: WebviewWindow, serial: State<Serial>) -> Vec<PortInfo> {
    let choices = serial.choices.lock().unwrap();
    choices
        .get(window.label())
        .map(|c| c.ports.clone())
        .unwrap_or_default()
}

#[tauri::command]
pub fn serial_answer(window: WebviewWindow, serial: State<Serial>, port_id: Option<String>) {
    let choice = serial.choices.lock().unwrap().remove(window.label());
    if let Some(choice) = choice {
        let _ = choice.reply.send(port_id);
    }
    let _ = window.close();
}

#[tauri::command]
pub async fn serial_open(
    app: AppHandle,
    window: WebviewWindow,
    port_id: String,
    options: OpenOptions,
) -> Result<u32, String> {
    let owner = window.label().to_string();
    blocking(move || {
        let hardware = options.flow_control == "hardware";
        let builder = serialport::new(port_id, options.baud_rate)
            .data_bits(match options.data_bits {
                7 => DataBits::Seven,
                _ => DataBits::Eight,
            })
            .stop_bits(match options.stop_bits {
                2 => StopBits::Two,
                _ => StopBits::One,
            })
            .parity(match options.parity.as_str() {
                "even" => Parity::Even,
                "odd" => Parity::Odd,
                _ => Parity::None,
            })
            .flow_control(if hardware {
                FlowControl::Hardware
            } else {
                FlowControl::None
            })
            .timeout(Duration::from_millis(200))
            .dtr_on_open(true);
        // 上一个页面的串口可能正在释放，稍等后再试一次。
        let mut port = builder
            .clone()
            .open()
            .or_else(|_| {
                thread::sleep(Duration::from_millis(300));
                builder.open()
            })
            .map_err(|e| e.to_string())?;
        // Chromium 打开串口时会同时拉高 DTR 和 RTS，部分设备依赖它供电。
        if !hardware {
            let _ = port.write_request_to_send(true);
        }
        let writer = port.try_clone().map_err(|e| e.to_string())?;
        let serial = app.state::<Serial>();
        let id = serial.next_id.fetch_add(1, Ordering::Relaxed);
        serial.open.lock().unwrap().insert(
            id,
            Arc::new(OpenPort {
                owner,
                reader: Mutex::new(port),
                writer: Mutex::new(writer),
                closed: AtomicBool::new(false),
            }),
        );
        Ok(id)
    })
    .await
}

/// 等到有数据才返回；返回空内容表示串口已关闭。
#[tauri::command]
pub async fn serial_read(
    window: WebviewWindow,
    serial: State<'_, Serial>,
    id: u32,
) -> Result<Response, String> {
    let port = serial.get(id, window.label())?;
    let data = blocking(move || port.read()).await?;
    Ok(Response::new(data))
}

#[tauri::command]
pub async fn serial_write(
    window: WebviewWindow,
    serial: State<'_, Serial>,
    id: u32,
    data: Vec<u8>,
) -> Result<(), String> {
    let port = serial.get(id, window.label())?;
    blocking(move || port.write(&data)).await
}

fn retryable(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::TimedOut | ErrorKind::Interrupted | ErrorKind::WouldBlock
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputSignals {
    data_terminal_ready: Option<bool>,
    request_to_send: Option<bool>,
    r#break: Option<bool>,
}

#[tauri::command]
pub async fn serial_set_signals(
    window: WebviewWindow,
    serial: State<'_, Serial>,
    id: u32,
    signals: OutputSignals,
) -> Result<(), String> {
    let port = serial.get(id, window.label())?;
    blocking(move || {
        let mut port = port.writer.lock().unwrap();
        let mut result = Ok(());
        if let Some(on) = signals.data_terminal_ready {
            result = result.and(port.write_data_terminal_ready(on));
        }
        if let Some(on) = signals.request_to_send {
            result = result.and(port.write_request_to_send(on));
        }
        if let Some(on) = signals.r#break {
            result = result.and(if on {
                port.set_break()
            } else {
                port.clear_break()
            });
        }
        result.map_err(|e| e.to_string())
    })
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InputSignals {
    clear_to_send: bool,
    data_carrier_detect: bool,
    data_set_ready: bool,
    ring_indicator: bool,
}

#[tauri::command]
pub async fn serial_get_signals(
    window: WebviewWindow,
    serial: State<'_, Serial>,
    id: u32,
) -> Result<InputSignals, String> {
    let port = serial.get(id, window.label())?;
    blocking(move || {
        let mut port = port.writer.lock().unwrap();
        let mut read = || -> serialport::Result<InputSignals> {
            Ok(InputSignals {
                clear_to_send: port.read_clear_to_send()?,
                data_carrier_detect: port.read_carrier_detect()?,
                data_set_ready: port.read_data_set_ready()?,
                ring_indicator: port.read_ring_indicator()?,
            })
        };
        read().map_err(|e| e.to_string())
    })
    .await
}

/// 返回时系统句柄已释放，网页可以立即重新打开同一串口。
#[tauri::command]
pub async fn serial_close(app: AppHandle, window: WebviewWindow, id: u32) -> Result<(), String> {
    let serial = app.state::<Serial>();
    if serial.get(id, window.label()).is_err() {
        return Ok(());
    }
    let port = serial.open.lock().unwrap().remove(&id);
    blocking(move || {
        port.into_iter().for_each(shut);
        Ok(())
    })
    .await
}

fn take_owned(app: &AppHandle, owner: &str) -> Vec<Arc<OpenPort>> {
    let serial = app.state::<Serial>();
    let mut open = serial.open.lock().unwrap();
    let ids: Vec<u32> = open
        .iter()
        .filter(|(_, p)| p.owner == owner)
        .map(|(id, _)| *id)
        .collect();
    ids.iter().filter_map(|id| open.remove(id)).collect()
}

fn shut(port: Arc<OpenPort>) {
    port.closed.store(true, Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(2);
    while Arc::strong_count(&port) > 1 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
}

/// 窗口销毁或跳转到新页面时，释放它的串口和未完成的选择框。
pub fn release(app: &AppHandle, label: &str) {
    app.state::<Serial>().choices.lock().unwrap().remove(label);
    for port in take_owned(app, label) {
        port.closed.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn transfers_data_and_stops_on_close() {
        let open = |port: serialport::TTYPort| {
            Arc::new(OpenPort {
                owner: String::new(),
                writer: Mutex::new(port.try_clone().unwrap()),
                reader: Mutex::new(Box::new(port)),
                closed: AtomicBool::new(false),
            })
        };
        let (a, b) = serialport::TTYPort::pair().unwrap();
        let (a, b) = (open(a), open(b));

        let sent: Vec<u8> = (0..600).map(|i| b'a' + (i % 26) as u8).collect();
        a.write(&sent).unwrap();
        let mut received = Vec::new();
        while received.len() < sent.len() {
            received.extend(b.read().unwrap());
        }
        assert_eq!(received, sent);

        let reading = thread::spawn({
            let b = b.clone();
            move || b.read()
        });
        shut(b);
        assert_eq!(reading.join().unwrap(), Ok(Vec::new()));
    }

    #[test]
    fn usb_ids_are_decimal_strings() {
        let info = PortInfo::from(SerialPortInfo {
            port_name: "COM3".into(),
            port_type: SerialPortType::UsbPort(serialport::UsbPortInfo {
                vid: 0x1a86,
                pid: 0x7523,
                serial_number: None,
                manufacturer: None,
                product: Some("USB-SERIAL CH340 (COM3)".into()),
            }),
        });
        assert_eq!(
            serde_json::to_value(info).unwrap(),
            serde_json::json!({
                "portId": "COM3",
                "portName": "COM3",
                "displayName": "USB-SERIAL CH340 (COM3)",
                "vendorId": "6790",
                "productId": "29987",
            })
        );
    }
}
