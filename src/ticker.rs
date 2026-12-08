//! 计时唤醒器。
//!
//! 关键约束：不轮询。空闲（全部暂停 / 完成）时后台线程阻塞在条件变量上，
//! 一次唤醒都不发生；只有存在运行中的组时，才每 1 秒发一次 tick。
//! 真正的时间推进仍在 UI 线程做（`Signal` 只能在 UI 线程读写）。

use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use windui::prelude::Sender;

struct Shared {
    state: Mutex<State>,
    cv: Condvar,
}

struct State {
    active: bool,
    tx: Option<Sender<()>>,
}

/// 可跨闭包拷贝的句柄。
#[derive(Clone)]
pub struct Ticker {
    shared: Arc<Shared>,
}

impl Ticker {
    pub fn new() -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                active: false,
                tx: None,
            }),
            cv: Condvar::new(),
        });

        let worker = shared.clone();
        thread::spawn(move || loop {
            // 不活跃时睡在条件变量上：不占 CPU，也不产生唤醒。
            let mut st = worker.state.lock().unwrap();
            while !st.active {
                st = worker.cv.wait(st).unwrap();
            }
            let tx = st.tx.clone();
            drop(st);

            thread::sleep(Duration::from_millis(1000));

            // 睡眠期间被暂停：这次唤醒作废。
            if !worker.state.lock().unwrap().active {
                continue;
            }
            let Some(tx) = tx else { continue };
            if tx.send(()).is_err() {
                break;
            }
        });

        Self { shared }
    }

    /// 绑定 `App::channel` 的发送端（通道创建晚于 Ticker 时用）。
    pub fn attach(&self, tx: Sender<()>) {
        self.shared.state.lock().unwrap().tx = Some(tx);
    }

    /// 告诉后台线程「现在有没有组在跑」。
    pub fn set(&self, active: bool) {
        let mut st = self.shared.state.lock().unwrap();
        if st.active != active {
            st.active = active;
            if active {
                self.shared.cv.notify_all();
            }
        }
    }
}
