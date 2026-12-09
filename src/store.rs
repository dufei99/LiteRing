//! 设置持久化：一个极简的 key=value 文本文件（刻意不引 serde，保持体积）。
//!
//! 位置优先级：**exe 同目录的 `LiteRing.cfg`**（存在即用，绿色便携）→
//! `%APPDATA%\LiteRing\settings.cfg`。
//!
//! 格式：
//! ```text
//! size=80
//! pos=910,470
//! group=900,180,4,4FC3F7,81C784,1   # 工作,休息,重复,工作色,休息色,启用
//! ```

use std::path::PathBuf;

use windui::geometry::Color;
use windui::signal::Signal;

use crate::model::{AppState, Group};

pub struct Saved {
    pub groups: Vec<Group>,
    pub size: f32,
    pub pos: Option<(i32, i32)>,
}

fn exe_cfg() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("LiteRing.cfg")))
        .unwrap_or_else(|| PathBuf::from("LiteRing.cfg"))
}

fn appdata_cfg() -> PathBuf {
    match std::env::var_os("APPDATA") {
        Some(d) => PathBuf::from(d).join("LiteRing").join("settings.cfg"),
        None => exe_cfg(),
    }
}

/// 读写共用的路径：exe 同目录有配置就继续用它，否则用 APPDATA。
fn cfg_path() -> PathBuf {
    let exe = exe_cfg();
    if exe.exists() {
        exe
    } else {
        appdata_cfg()
    }
}

pub fn load() -> Option<Saved> {
    let text = std::fs::read_to_string(cfg_path()).ok()?;
    let mut groups = Vec::new();
    let mut size = 80.0f32;
    let mut pos = None;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        match k.trim() {
            "size" => size = v.trim().parse().unwrap_or(80.0),
            "pos" => {
                let mut it = v.split(',');
                if let (Some(x), Some(y)) = (it.next(), it.next()) {
                    if let (Ok(x), Ok(y)) = (x.trim().parse(), y.trim().parse()) {
                        pos = Some((x, y));
                    }
                }
            }
            "group" => {
                let f: Vec<&str> = v.split(',').map(|s| s.trim()).collect();
                if f.len() < 5 {
                    continue;
                }
                let num = |i: usize, d: f64| f[i].parse::<f64>().unwrap_or(d);
                let color = |i: usize, d: u32| {
                    u32::from_str_radix(f[i].trim_start_matches('#'), 16).unwrap_or(d)
                };
                let mut g = Group::new(
                    num(0, 900.0).round() as u32,
                    num(1, 180.0).round() as u32,
                    Color::hex(color(3, 0x4FC3F7)),
                    Color::hex(color(4, 0x81C784)),
                    num(2, 1.0).round().max(1.0) as u32,
                );
                g.enabled = f.get(5).map(|s| *s != "0").unwrap_or(true);
                if let Some(s) = f.get(6) {
                    g.sound_work = s.to_string();
                }
                g.remind = f.get(7).map(|s| *s != "0").unwrap_or(false);
                if let Some(s) = f.get(8) {
                    g.sound_rest = s.to_string();
                }
                // 组名允许含逗号：取第 9 段之后全部拼回来。
                if f.len() > 9 {
                    g.name = f[9..].join(",");
                }
                groups.push(g);
            }
            _ => {}
        }
    }
    if groups.is_empty() {
        return None;
    }
    Some(Saved {
        groups,
        size: size.clamp(40.0, 600.0),
        pos,
    })
}

/// 立刻把当前状态与窗口位置写盘（设置确认、拖动结束、退出时调用）。
pub fn save_now(state: Signal<AppState>) {
    let (groups, size) = state.with(|s| (s.groups.clone(), s.window_size));
    let hwnd = crate::present::main_hwnd();
    let pos = if hwnd != 0 {
        Some(crate::present::window_pos(hwnd))
    } else {
        None
    };
    write(&groups, size, pos);
}

fn write(groups: &[Group], size: f32, pos: Option<(i32, i32)>) {
    let mut out = String::new();
    out.push_str(&format!("size={}\n", size.round() as i32));
    if let Some((x, y)) = pos {
        out.push_str(&format!("pos={x},{y}\n"));
    }
    for g in groups {
        out.push_str(&format!(
            "group={},{},{},{:06X},{:06X},{},{},{},{},{}\n",
            g.work_seconds,
            g.rest_seconds,
            g.repeat,
            (g.work_color.r as u32) << 16 | (g.work_color.g as u32) << 8 | g.work_color.b as u32,
            (g.rest_color.r as u32) << 16 | (g.rest_color.g as u32) << 8 | g.rest_color.b as u32,
            if g.enabled { 1 } else { 0 },
            g.sound_work,
            if g.remind { 1 } else { 0 },
            g.sound_rest,
            g.name,
        ));
    }
    let path = cfg_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, out);
}
