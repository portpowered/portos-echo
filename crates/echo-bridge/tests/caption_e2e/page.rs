//! A paired screen stream read the way the page reads it, with the arrival
//! time of every record.
use super::*;
use echo_screen_contract::{
    ScreenFrame,
    caption::{CaptionBody, CaptionEvent, CaptionLang, CaptionSegment},
};
use tokio::{io::AsyncBufRead, net::TcpStream};

/// One caption event as it arrived.
#[derive(Clone, Debug)]
pub(super) struct Caption {
    pub(super) arrived: Instant,
    /// None for a clear.
    pub(super) line: Option<u64>,
    pub(super) text: String,
    /// The line's language and segments; `und` and none for a clear.
    pub(super) lang: CaptionLang,
    pub(super) segments: Vec<CaptionSegment>,
    pub(super) done: bool,
    /// When the page shows it: arrival plus the sender's `at_ms - sent_ms`.
    pub(super) shows: Instant,
}

#[derive(Default)]
pub(super) struct Records {
    pub(super) captions: Vec<Caption>,
    pub(super) frames: Vec<ScreenFrame>,
    /// Every data line, for words that must never reach a screen.
    pub(super) raw: String,
}

pub(super) struct Page {
    records: Arc<Mutex<Records>>,
    reader: tokio::task::JoinHandle<()>,
}

impl Page {
    pub(super) async fn open(address: std::net::SocketAddr, captions: bool) -> Self {
        let stream = request(TcpStream::connect(address).await.unwrap(), captions).await;
        Self::read(stream)
    }

    /// Start reading a stream whose response head is already consumed.
    pub(super) fn read<R: AsyncBufRead + Unpin + Send + 'static>(stream: R) -> Self {
        let records = Arc::<Mutex<Records>>::default();
        let reader = tokio::spawn(collect(stream, records.clone()));
        Self { records, reader }
    }

    pub(super) fn captions(&self) -> Vec<Caption> {
        self.records.lock().unwrap().captions.clone()
    }

    pub(super) fn frames(&self) -> Vec<ScreenFrame> {
        self.records.lock().unwrap().frames.clone()
    }

    pub(super) fn holds(&self, word: &str) -> bool {
        self.records.lock().unwrap().raw.contains(word)
    }

    /// Wait for a caption event matching `wanted`.
    pub(super) async fn until(&self, wanted: impl Fn(&Caption) -> bool) -> Caption {
        loop {
            if let Some(caption) = self.captions().into_iter().find(&wanted) {
                return caption;
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// Wait until `count` clears have arrived.
    pub(super) async fn cleared(&self, count: usize) {
        while self.captions().iter().filter(|caption| caption.line.is_none()).count() < count {
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    pub(super) fn stop(self) {
        self.reader.abort();
    }
}

/// Ask for the paired stream and read its response head.
pub(super) async fn request<S>(mut stream: S, captions: bool) -> BufReader<S>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    ask(&mut stream, captions).await;
    let mut stream = BufReader::new(stream);
    head(&mut stream).await;
    stream
}

pub(super) async fn ask(stream: &mut (impl tokio::io::AsyncWrite + Unpin), captions: bool) {
    let query = if captions { "&captions=1" } else { "" };
    let head = format!("GET /events?token=synthetic-screen-pair{query} HTTP/1.1\r\nHost: local\r\n\r\n");
    stream.write_all(head.as_bytes()).await.unwrap();
}

/// Read the response head.
pub(super) async fn head(stream: &mut (impl AsyncBufRead + Unpin)) {
    let mut line = String::new();
    stream.read_line(&mut line).await.unwrap();
    assert_eq!(line, "HTTP/1.1 200 OK\r\n");
    loop {
        line.clear();
        stream.read_line(&mut line).await.unwrap();
        if line == "\r\n" {
            return;
        }
    }
}

/// Server-sent records: a named `caption` event, or an unnamed screen frame.
async fn collect<R: AsyncBufRead + Unpin>(stream: R, records: Arc<Mutex<Records>>) {
    let mut lines = stream.lines();
    let mut event = None;
    while let Ok(Some(line)) = lines.next_line().await {
        if let Some(name) = line.strip_prefix("event: ") {
            event = Some(name.to_owned());
        } else if let Some(data) = line.strip_prefix("data: ") {
            let mut records = records.lock().unwrap();
            records.raw.push_str(data);
            match event.as_deref() {
                Some("caption") => records.captions.push(caption(data)),
                None => records.frames.push(serde_json::from_str(data).unwrap()),
                Some(_) => (),
            }
        } else if line.is_empty() {
            event = None;
        }
    }
}

fn caption(data: &str) -> Caption {
    let arrived = Instant::now();
    let event: CaptionEvent = serde_json::from_str(data).unwrap();
    let lead = Duration::from_millis(event.at_ms.saturating_sub(event.sent_ms));
    let shows = arrived + lead;
    match event.body {
        CaptionBody::Line {
            line,
            lang,
            segments,
            done,
        } => Caption {
            arrived,
            line: Some(line),
            text: segments.iter().map(CaptionSegment::text).collect(),
            lang,
            segments,
            done,
            shows,
        },
        CaptionBody::Clear => Caption {
            arrived,
            line: None,
            text: String::new(),
            lang: CaptionLang::Und,
            segments: Vec::new(),
            done: true,
            shows,
        },
    }
}

/// Each line's last text, in line order; the lines must be numbered from
/// `first` without a gap and each must end done.
pub(super) fn lines(captions: &[Caption], first: u64) -> Vec<String> {
    let mut lines: Vec<(u64, String, bool)> = Vec::new();
    for caption in captions {
        let Some(line) = caption.line else { continue };
        match lines.iter_mut().find(|(number, ..)| *number == line) {
            Some(last) => (last.1, last.2) = (caption.text.clone(), caption.done),
            None => lines.push((line, caption.text.clone(), caption.done)),
        }
    }
    for (index, (line, _, done)) in lines.iter().enumerate() {
        assert_eq!(
            *line,
            first + u64::try_from(index).unwrap(),
            "line numbers run without a gap"
        );
        assert!(*done, "line {line} ends done");
    }
    lines.into_iter().map(|(_, text, _)| text).collect()
}
