use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crate::platform;

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypingEndReason {
    Completed,
    Stopped,
    Failed,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct TypingResult {
    pub reason: TypingEndReason,
    pub chars_sent: usize,
    pub total_chars: usize,
    pub message: String,
}

#[derive(Debug, Clone)]
pub enum TypingEvent {
    Status { session_id: u64, text: String },
    Progress { session_id: u64, sent: usize, total: usize },
    Finished { session_id: u64, result: TypingResult },
}

pub struct TypingService {
    pub events_rx: Receiver<TypingEvent>,
    events_tx: Sender<TypingEvent>,
    cancel_flag: Arc<AtomicBool>,
    is_typing: Arc<AtomicBool>,
    session_counter: Arc<AtomicU64>,
}

impl TypingService {
    pub fn new() -> Self {
        let (events_tx, events_rx) = mpsc::channel();
        Self {
            events_rx,
            events_tx,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            is_typing: Arc::new(AtomicBool::new(false)),
            session_counter: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn is_typing(&self) -> bool {
        self.is_typing.load(Ordering::SeqCst)
    }

    pub fn stop(&self) {
        if self.is_typing() {
            self.cancel_flag.store(true, Ordering::SeqCst);
        }
    }

    pub fn start_typing(
        &mut self,
        text: String,
        delay_sec: f64,
        interval_ms: i32,
    ) -> u64 {
        // 先中断旧任务
        if self.is_typing() {
            self.cancel_flag.store(true, Ordering::SeqCst);
            thread::sleep(Duration::from_millis(80));
        }

        let session_id = self.session_counter.fetch_add(1, Ordering::SeqCst) + 1;
        let cancel_flag = Arc::new(AtomicBool::new(false));
        self.cancel_flag = cancel_flag.clone();
        self.is_typing.store(true, Ordering::SeqCst);

        let is_typing = self.is_typing.clone();
        let session_counter = self.session_counter.clone();
        let tx = self.events_tx.clone();

        thread::Builder::new()
            .name("p2t-typer".into())
            .spawn(move || {
                let processed = text.replace("\r\n", "\n").replace('\r', "\n");
                let chars: Vec<char> = processed.chars().collect();
                let total_chars = chars.len();
                let mut chars_sent = 0usize;

                // 倒计时阶段
                if delay_sec > 0.0 {
                    let steps = (delay_sec * 10.0).round() as i32;
                    for i in (1..=steps).rev() {
                        if cancel_flag.load(Ordering::SeqCst) {
                            finish(
                                &tx,
                                &is_typing,
                                &session_counter,
                                session_id,
                                TypingResult {
                                    reason: TypingEndReason::Stopped,
                                    chars_sent: 0,
                                    total_chars,
                                    message: "尚未开始输入即被停止".into(),
                                },
                            );
                            return;
                        }
                        let rem = i as f64 / 10.0;
                        let _ = tx.send(TypingEvent::Status {
                            session_id,
                            text: format!("将在 {rem:.1} 秒后开始输入…"),
                        });
                        thread::sleep(Duration::from_millis(100));
                    }
                }

                let _ = tx.send(TypingEvent::Status {
                    session_id,
                    text: "正在模拟输入…".into(),
                });

                let interval = interval_ms.max(0) as u64;
                for (idx, ch) in chars.iter().enumerate() {
                    if cancel_flag.load(Ordering::SeqCst) {
                        finish(
                            &tx,
                            &is_typing,
                            &session_counter,
                            session_id,
                            TypingResult {
                                reason: TypingEndReason::Stopped,
                                chars_sent,
                                total_chars,
                                message: format!("已输入 {chars_sent} / {total_chars} 个字符"),
                            },
                        );
                        return;
                    }

                    match *ch {
                        '\n' => platform::send_newline(),
                        '\t' => platform::send_tab(),
                        other => platform::send_char(other),
                    }

                    chars_sent = idx + 1;
                    if chars_sent == total_chars || chars_sent % 5 == 0 {
                        let _ = tx.send(TypingEvent::Progress {
                            session_id,
                            sent: chars_sent,
                            total: total_chars,
                        });
                    }

                    if interval > 0 {
                        thread::sleep(Duration::from_millis(interval));
                    }
                }

                finish(
                    &tx,
                    &is_typing,
                    &session_counter,
                    session_id,
                    TypingResult {
                        reason: TypingEndReason::Completed,
                        chars_sent,
                        total_chars,
                        message: format!("已输入 {chars_sent} 个字符"),
                    },
                );
            })
            .ok();

        session_id
    }
}

fn finish(
    tx: &Sender<TypingEvent>,
    is_typing: &AtomicBool,
    session_counter: &AtomicU64,
    session_id: u64,
    result: TypingResult,
) {
    if session_counter.load(Ordering::SeqCst) == session_id {
        is_typing.store(false, Ordering::SeqCst);
    }
    let _ = tx.send(TypingEvent::Finished { session_id, result });
}
