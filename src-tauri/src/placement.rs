//! 页面窗口放在哪台显示器的什么位置。

use std::sync::mpsc;
use tauri::AppHandle;

/// 同一显示器上的窗口依次错开的距离，单位为逻辑像素。
const OFFSET: f64 = 32.0;
/// 错开到第几个后回到起点，避免移出屏幕。
const OFFSET_LIMIT: usize = 8;

/// 坐标采用系统的桌面坐标系：Windows 为物理像素，其他系统为逻辑像素。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    origin: (f64, f64),
    /// 去掉任务栏等之后的可用区域。
    area: Area,
    /// 1 个逻辑像素等于多少桌面坐标单位。
    pub scale: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Area {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// 全部显示器：主显示器在最前，其余从左到右、从上到下。取不到时为空。
pub fn screens(app: &AppHandle) -> Vec<Screen> {
    let (tx, rx) = mpsc::channel();
    let handle = app.clone();
    // GTK 只能在主线程上查询显示器。
    let queued = app.run_on_main_thread(move || {
        let monitors = handle.available_monitors().unwrap_or_default();
        let primary = handle.primary_monitor().ok().flatten();
        let _ = tx.send((monitors, primary));
    });
    if queued.is_err() {
        return Vec::new();
    }
    let Ok((monitors, primary)) = rx.recv() else {
        return Vec::new();
    };
    let mut screens: Vec<Screen> = monitors.iter().map(Screen::new).collect();
    sort(&mut screens, primary.as_ref().map(|m| Screen::new(m).origin));
    screens
}

fn sort(screens: &mut [Screen], primary: Option<(f64, f64)>) {
    screens.sort_by(|a, b| {
        let secondary = |screen: &Screen| Some(screen.origin) != primary;
        secondary(a)
            .cmp(&secondary(b))
            .then(a.origin.0.total_cmp(&b.origin.0))
            .then(a.origin.1.total_cmp(&b.origin.1))
    });
}

impl Screen {
    fn new(monitor: &tauri::Monitor) -> Self {
        let scale = monitor.scale_factor();
        // Tauri 给出的都是物理像素，这里换算为桌面坐标。
        let ratio = if cfg!(windows) { 1.0 } else { scale };
        let (origin, area) = (monitor.position(), monitor.work_area());
        Self {
            origin: (origin.x as f64 / ratio, origin.y as f64 / ratio),
            area: Area {
                x: area.position.x as f64 / ratio,
                y: area.position.y as f64 / ratio,
                width: area.size.width as f64 / ratio,
                height: area.size.height as f64 / ratio,
            },
            scale: if cfg!(windows) { scale } else { 1.0 },
        }
    }

    /// 窗口左上角的桌面坐标。`size` 是窗口在该显示器上的大小，单位为桌面坐标；
    /// `position` 是相对可用区域的逻辑坐标，`None` 表示居中；`slot` 是错开序号。
    pub fn place(
        &self,
        size: (f64, f64),
        position: Option<(f64, f64)>,
        slot: usize,
    ) -> (f64, f64) {
        let axis = |start: f64, length: f64, size: f64, offset: Option<f64>| {
            // 窗口比可用区域大时靠左上对齐，保证标题栏可见。
            let room = (length - size).max(0.0);
            let offset = offset.map_or(room / 2.0, |n| (n * self.scale).min(room));
            start + offset + (slot % OFFSET_LIMIT) as f64 * OFFSET * self.scale
        };
        (
            axis(self.area.x, self.area.width, size.0, position.map(|p| p.0)),
            axis(self.area.y, self.area.height, size.1, position.map(|p| p.1)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(x: f64, y: f64, scale: f64) -> Screen {
        Screen {
            origin: (x, y),
            area: Area {
                x,
                y: y + 40.0,
                width: 1920.0,
                height: 1040.0,
            },
            scale,
        }
    }

    #[test]
    fn numbers_primary_first_then_left_to_right() {
        let [left, main, top, bottom] =
            [(-1920.0, 0.0), (0.0, 0.0), (1920.0, -500.0), (1920.0, 580.0)]
                .map(|(x, y)| screen(x, y, 1.0));
        let mut screens = [bottom, top, main, left];
        sort(&mut screens, Some(main.origin));
        assert_eq!(screens, [main, left, top, bottom]);
        sort(&mut screens, None);
        assert_eq!(screens, [left, main, top, bottom]);
    }

    #[test]
    fn places_windows_inside_the_screen() {
        let left = screen(-1920.0, 0.0, 1.0);
        let size = (1000.0, 640.0);
        assert_eq!(left.place(size, None, 0), (-1460.0, 240.0));
        assert_eq!(left.place(size, None, 2), (-1396.0, 304.0));
        assert_eq!(left.place(size, Some((100.0, 50.0)), 0), (-1820.0, 90.0));
        assert_eq!(left.place(size, Some((5000.0, 0.0)), 0), (-1000.0, 40.0));
        // 窗口比屏幕大。
        assert_eq!(left.place((3000.0, 2000.0), None, 0), (-1920.0, 40.0));

        let scaled = screen(1920.0, 0.0, 1.5);
        assert_eq!(scaled.place(size, Some((100.0, 0.0)), 1), (2118.0, 88.0));
    }
}
