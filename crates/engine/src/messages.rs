//! The Messages log and the unification of ingest's and filetypes' message types (checklist
//! item 3). Both crates render through `core::serilog` with CRLF already stripped; the engine
//! forwards the text as written.

use std::collections::VecDeque;
use std::sync::Mutex;
use timeline_reviewer_core::engine::EventSink;
use timeline_reviewer_core::ipc::StreamEvent;
use timeline_reviewer_core::{FileId, Message, MessageLevel};
use timeline_reviewer_filetypes::loader::{MessageLevel as FtLevel, MessageSink};

/// Keeps the Messages log in memory (capped) and forwards each line to the file's sink.
#[derive(Default)]
pub struct Log {
    lines: Mutex<VecDeque<Message>>,
    queue: Mutex<MessageQueue>,
    transcript: Mutex<String>,
}

const LOG_CAP: usize = 100_000;

impl Log {
    pub fn new() -> Self {
        Self {
            lines: Mutex::new(VecDeque::new()),
            queue: Mutex::new(MessageQueue::default()),
            transcript: Mutex::new(String::new()),
        }
    }

    pub fn push(&self, m: Message) {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .emit(format_line(secs, m.level, &m.text));
        let mut l = self.lines.lock().unwrap_or_else(|e| e.into_inner());
        // A ring: the oldest line goes first, in O(1) (`Vec::remove(0)` shifted 100k lines).
        if l.len() >= LOG_CAP {
            l.pop_front();
        }
        l.push_back(m);
    }

    /// the Messages window flush (the window calls it every 250 ms): returns the window text after it.
    pub fn flush_window(&self) -> String {
        let mut t = self.transcript.lock().unwrap_or_else(|e| e.into_inner());
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .flush(&mut t);
        t.clone()
    }

    pub fn snapshot(&self) -> Vec<Message> {
        self.lines
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    /// Logs and emits one line.
    pub fn emit(
        &self,
        sink: &dyn EventSink,
        level: MessageLevel,
        text: String,
        file: Option<FileId>,
    ) {
        let message = Message { level, text, file };
        self.push(message.clone());
        sink.emit(StreamEvent::Log { message });
    }
}

/// Adapts filetypes' `MessageSink` (`Debug` lines are not shown: View | Show Debug messages is
/// off by default) into a buffer of core messages.
#[derive(Default)]
pub struct FtBuffer(pub Vec<Message>);

impl MessageSink for FtBuffer {
    fn message(&mut self, level: FtLevel, text: String) {
        let level = match level {
            FtLevel::Debug => return,
            FtLevel::Information => MessageLevel::Info,
            FtLevel::Warning => MessageLevel::Warning,
            FtLevel::Error => MessageLevel::Error,
        };
        self.0.push(Message {
            level,
            text,
            file: None,
        });
    }
}

/// True for ingest's per-field generic-CSV warning.
pub fn is_bad_data(m: &Message) -> bool {
    m.text.starts_with("Bad data found in ")
}

// ---- The Messages window queue (TLE's message sink, the Messages window flush) ----

/// TLE's message sink drops an event when more than this many are pending.
pub const QUEUE_CAP: i64 = 20_000;
/// the Messages window flush trims the window text above this many characters...
pub const TRANSCRIPT_MAX_CHARS: usize = 2_000_000;
/// ...so that about this many remain.
pub const TRANSCRIPT_KEEP_CHARS: usize = 1_000_000;

/// `yyyy-MM-dd HH:mm:ss [Level]: text` plus CRLF, in UTC, as TLE's message sink builds it. The
/// text is already rendered with its CRLF pairs removed (`core::serilog`).
pub fn format_line(unix_secs: i64, level: MessageLevel, text: &str) -> String {
    let days = unix_secs.div_euclid(86_400);
    let tod = unix_secs.rem_euclid(86_400);
    let (y, m, d) = timeline_reviewer_query::datetime::civil_from_days(
        days + timeline_reviewer_query::datetime::DAYS_TO_UNIX_EPOCH,
    );
    let name = match level {
        MessageLevel::Info => "Information",
        MessageLevel::Warning => "Warning",
        MessageLevel::Error => "Error",
    };
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} [{name}]: {text}\r\n",
        tod / 3600,
        tod % 3600 / 60,
        tod % 60
    )
}

/// The pending queue and drop counter of TLE's message sink. `emit` increments the counter before
/// anything else (`EMIT_COUNTS_BEFORE_RENDER`), so an event over the cap is dropped and counted
/// in `dropped`, and the counter is put back. `flush` is the Messages window flush.
#[derive(Debug, Default)]
pub struct MessageQueue {
    pending: std::collections::VecDeque<String>,
    queued: i64,
    dropped: i64,
}

impl MessageQueue {
    pub fn emit(&mut self, line: String) {
        self.queued += 1;
        if self.queued > QUEUE_CAP {
            self.queued -= 1;
            self.dropped += 1;
            return;
        }
        self.pending.push_back(line);
    }

    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    /// the Messages window flush against the window text `transcript` (the RichTextBox). Does nothing
    /// when nothing is pending and nothing was dropped.
    pub fn flush(&mut self, transcript: &mut String) {
        let dropped = std::mem::take(&mut self.dropped);
        if self.pending.is_empty() && dropped == 0 {
            return;
        }
        let mut sb = String::new();
        while let Some(l) = self.pending.pop_front() {
            self.queued -= 1;
            sb.push_str(&l);
        }
        if dropped > 0 {
            sb.push_str(&format!(
                "({} more messages not shown)\r\n",
                crate::pages::n0(dropped as u64)
            ));
        }
        let (tlen, slen) = (transcript.chars().count(), sb.chars().count());
        if tlen + slen > TRANSCRIPT_MAX_CHARS {
            let keep = TRANSCRIPT_KEEP_CHARS - slen.min(TRANSCRIPT_KEEP_CHARS);
            let keep = keep.min(tlen);
            *transcript = transcript.chars().skip(tlen - keep).collect();
        }
        // `AppendText(sb.ToString(len - 2,000,000, 2,000,000))` when the batch alone is longer.
        if slen > TRANSCRIPT_MAX_CHARS {
            transcript.extend(sb.chars().skip(slen - TRANSCRIPT_MAX_CHARS));
        } else {
            transcript.push_str(&sb);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_read_like_the_window() {
        assert_eq!(
            format_line(1_700_000_000, MessageLevel::Info, "hi"),
            "2023-11-14 22:13:20 [Information]: hi\r\n"
        );
    }

    #[test]
    fn queue_drops_over_the_cap_and_reports_the_count() {
        let mut q = MessageQueue::default();
        for i in 0..20_005 {
            q.emit(format!("{i}\r\n"));
        }
        assert_eq!(q.pending(), 20_000);
        let mut t = String::new();
        q.flush(&mut t);
        assert!(t.ends_with("(5 more messages not shown)\r\n"));
        assert_eq!(t.matches("\r\n").count(), 20_001);
        // The counter is back to zero after the flush, so a new event is accepted.
        q.emit("x\r\n".into());
        assert_eq!(q.pending(), 1);
        // Nothing pending, nothing dropped: no change.
        let mut q = MessageQueue::default();
        let mut t = String::from("keep");
        q.flush(&mut t);
        assert_eq!(t, "keep");
    }

    #[test]
    fn log_push_is_constant_time_past_the_cap_and_keeps_the_newest_lines() {
        let log = Log::new();
        let t0 = std::time::Instant::now();
        for i in 0..1_000_000u32 {
            log.push(Message {
                level: MessageLevel::Info,
                text: i.to_string(),
                file: None,
            });
        }
        let took = t0.elapsed();
        // `Vec::remove(0)` cost 94 microseconds a push past the cap (about 85 s for this loop).
        assert!(took.as_secs_f64() < 1.0, "1M pushes took {took:?}");
        let kept = log.snapshot();
        assert_eq!(kept.len(), LOG_CAP);
        assert_eq!(kept[0].text, (1_000_000 - LOG_CAP as u32).to_string());
        assert_eq!(kept[LOG_CAP - 1].text, "999999");
    }

    #[test]
    fn dropped_count_uses_n0() {
        let mut q = MessageQueue {
            queued: QUEUE_CAP,
            ..MessageQueue::default()
        };
        for _ in 0..1_234 {
            q.emit("x".into());
        }
        let mut t = String::new();
        q.flush(&mut t);
        assert_eq!(t, "(1,234 more messages not shown)\r\n");
    }

    #[test]
    fn transcript_trims_the_oldest_text_to_about_a_million() {
        let mut q = MessageQueue::default();
        let mut t = "a".repeat(1_999_990);
        q.emit("b".repeat(20));
        q.flush(&mut t);
        // keep = 1,000,000 - 20 old characters, then the 20 new ones.
        assert_eq!(t.chars().count(), 1_000_000);
        assert!(t.ends_with(&"b".repeat(20)));
        // A batch longer than the cap: only its last 2,000,000 characters are appended.
        let mut t = "old".to_string();
        let mut q = MessageQueue::default();
        for _ in 0..3 {
            q.emit("c".repeat(900_000));
        }
        q.flush(&mut t);
        assert_eq!(t.chars().count(), TRANSCRIPT_MAX_CHARS);
    }
}
