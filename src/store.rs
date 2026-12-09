//! 设置持久化：JSON 存盘（serde_json），旧版 key=value 配置会自动迁移一次。
//!
//! 位置优先级：**exe 同目录的 `LiteRing.json`**（存在即用，绿色便携）→
//! `%APPDATA%\LiteRing\settings.json`。旧版文件名（`.cfg`）只用于迁移读取。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use windui::geometry::Color;
use windui::signal::Signal;

use crate::model::{AppState, Group};

pub struct Saved {
    pub groups: Vec<Group>,
    pub size: f32,
    pub pos: Option<(i32, i32)>,
    pub topmost: bool,
}

/// 磁盘上的结构（颜色用 `#RRGGBB` 字符串，便于手改）。
#[derive(Serialize, Deserialize)]
struct File {
    #[serde(default = "d_size")]
    size: f32,
    #[serde(default)]
    pos: Option<(i32, i32)>,
    #[serde(default = "d_true")]
    topmost: bool,
    #[serde(default)]
    groups: Vec<GroupCfg>,
}

#[derive(Serialize, Deserialize)]
struct GroupCfg {
    #[serde(default = "d_work")]
    work: u32,
    #[serde(default = "d_rest")]
    rest: u32,
    #[serde(default = "d_repeat")]
    repeat: u32,
    #[serde(default = "d_work_color")]
    work_color: String,
    #[serde(default = "d_rest_color")]
    rest_color: String,
    #[serde(default = "d_true")]
    enabled: bool,
    #[serde(default)]
    sound_work: String,
    #[serde(default)]
    sound_rest: String,
    #[serde(default)]
    remind: bool,
    #[serde(default)]
    name: String,
}

fn d_size() -> f32 {
    80.0
}
fn d_work() -> u32 {
    900
}
fn d_rest() -> u32 {
    180
}
fn d_repeat() -> u32 {
    1
}
fn d_work_color() -> String {
    "#4FC3F7".into()
}
fn d_rest_color() -> String {
    "#5F6672".into()
}
fn d_true() -> bool {
    true
}

fn exe_json() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("LiteRing.json")))
        .unwrap_or_else(|| PathBuf::from("LiteRing.json"))
}

fn appdata_json() -> PathBuf {
    match std::env::var_os("APPDATA") {
        Some(d) => PathBuf::from(d).join("LiteRing").join("settings.json"),
        None => exe_json(),
    }
}

/// 读写共用的路径：exe 同目录有配置就继续用它，否则用 APPDATA。
fn cfg_path() -> PathBuf {
    let exe = exe_json();
    if exe.exists() {
        exe
    } else {
        appdata_json()
    }
}

fn hex_of(c: Color) -> String {
    format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b)
}

fn color_of(s: &str, fallback: u32) -> Color {
    let t = s.trim().trim_start_matches('#');
    Color::hex(u32::from_str_radix(t, 16).unwrap_or(fallback))
}

pub fn load() -> Option<Saved> {
    if let Ok(text) = std::fs::read_to_string(cfg_path()) {
        if let Ok(f) = serde_json::from_str::<File>(&text) {
            if !f.groups.is_empty() {
                let groups = f
                    .groups
                    .iter()
                    .map(|g| {
                        let mut g2 = Group::new(
                            g.work.clamp(1, 86400),
                            g.rest.clamp(1, 86400),
                            color_of(&g.work_color, 0x4FC3F7),
                            color_of(&g.rest_color, 0x5F6672),
                            g.repeat.clamp(1, 999),
                        );
                        g2.enabled = g.enabled;
                        g2.sound_work = g.sound_work.clone();
                        g2.sound_rest = g.sound_rest.clone();
                        g2.remind = g.remind;
                        g2.name = g.name.clone();
                        g2
                    })
                    .collect();
                return Some(Saved {
                    groups,
                    size: f.size.clamp(40.0, 600.0),
                    pos: f.pos,
                    topmost: f.topmost,
                });
            }
        }
    }
    // —— 旧版 key=value 迁移：读一次、转成 JSON 落盘 ——
    let legacy = cfg_path().with_extension("cfg");
    let text = std::fs::read_to_string(&legacy).ok()?;
    let saved = parse_legacy(&text)?;
    write(&saved.groups, saved.size, saved.pos, saved.topmost);
    let _ = std::fs::remove_file(legacy);
    Some(saved)
}

/// 旧格式：`group=工作,休息,重复,工作色,休息色,启用,工作音,提醒,休息音,组名`
fn parse_legacy(text: &str) -> Option<Saved> {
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
                let mut g = Group::new(
                    num(0, 900.0).round() as u32,
                    num(1, 180.0).round() as u32,
                    color_of(f[3], 0x4FC3F7),
                    color_of(f[4], 0x5F6672),
                    num(2, 1.0).round().max(1.0) as u32,
                );
                g.enabled = f.get(5).map(|s| *s != "0").unwrap_or(true);
                g.sound_work = f.get(6).unwrap_or(&"").to_string();
                g.remind = f.get(7).map(|s| *s != "0").unwrap_or(false);
                g.sound_rest = f.get(8).unwrap_or(&"").to_string();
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
        topmost: true,
    })
}

/// 立刻把当前状态与窗口位置写盘（设置确认、拖动结束、退出时调用）。
pub fn save_now(state: Signal<AppState>) {
    let (groups, size, topmost) = state.with(|s| (s.groups.clone(), s.window_size, s.topmost));
    let hwnd = crate::present::main_hwnd();
    let pos = if hwnd != 0 {
        Some(crate::present::window_pos(hwnd))
    } else {
        None
    };
    write(&groups, size, pos, topmost);
}

fn write(groups: &[Group], size: f32, pos: Option<(i32, i32)>, topmost: bool) {
    let file = File {
        size: size.round(),
        pos,
        topmost,
        groups: groups
            .iter()
            .map(|g| GroupCfg {
                work: g.work_seconds,
                rest: g.rest_seconds,
                repeat: g.repeat,
                work_color: hex_of(g.work_color),
                rest_color: hex_of(g.rest_color),
                enabled: g.enabled,
                sound_work: g.sound_work.clone(),
                sound_rest: g.sound_rest.clone(),
                remind: g.remind,
                name: g.name.clone(),
            })
            .collect(),
    };
    let text = serde_json::to_string_pretty(&file).unwrap_or_default();
    let path = cfg_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, text);
}
