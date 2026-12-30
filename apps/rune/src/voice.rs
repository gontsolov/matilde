//! The voice that reads a note aloud: a natural one that runs on this Mac once it has been
//! downloaded (Pocket TTS, spoken by the bundled `matilde-voice` helper), or the Mac's own `say`.
//!
//! The model is fetched only when asked for, from a pinned revision with pinned checksums, and the
//! helper runs with local paths only, so nothing that is read ever leaves the Mac. Text reaches the
//! helper through stdin and sound comes back through stdout: neither touches the disk nor the
//! process list.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

const SOURCE: &str = "https://huggingface.co/kyutai/pocket-tts-without-voice-cloning/resolve/0fc18535ef60b43603130f82832a2b6dbbe6b04b/languages/english";
/// Named after the model, so a later one can sit beside it.
const FOLDER: &str = "pocket-english-2026-10";
const CONFIG_FILE: &str = "voice.yaml";
/// Written last, so a folder that has it is complete.
const READY_FILE: &str = "ready";
/// A sentence that takes longer than this is read by the Mac's voice instead.
const SYNTHESIS_LIMIT: Duration = Duration::from_secs(30);
/// Ready-made sentences kept in memory: going back a sentence or two needs no new work.
const KEPT: usize = 8;
/// Set by the self-test, which should not talk to whoever is at the Mac.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
static MUTED: AtomicBool = AtomicBool::new(false);

struct Asset {
    path: &'static str,
    file: &'static str,
    bytes: u64,
    sha256: &'static str,
}

const ASSETS: &[Asset] = &[
    Asset { path: "model.safetensors", file: "model.safetensors", bytes: 219_029_196, sha256: "4c56cbd171c63e8a26ea61f5d48b8a0cd8f3c51f4652c0ab9a19bfcced8c931d" },
    Asset { path: "tokenizer.json", file: "tokenizer.json", bytes: 245_020, sha256: "f498428e1eafee50492f7be13dc9bfafcfc12e508cd0eb1b01c92ecd5d8c6687" },
    Asset { path: "embeddings/alba.safetensors", file: "alba.safetensors", bytes: 6_244_152, sha256: "5850f417028fb2bf6de31e5e395e56ee7a21ac0e52ef31aebd4a6a2847d72e9c" },
    Asset { path: "embeddings/mary.safetensors", file: "mary.safetensors", bytes: 5_949_240, sha256: "fc75f7c7cefa8c0b1957ac564037dfaac053dd067ceeffff27982f87314b5a35" },
    Asset { path: "embeddings/george.safetensors", file: "george.safetensors", bytes: 5_900_088, sha256: "566330f66e20f95efd4fbea1e399e26dd84cf8e3ab1606e0114604e473dbc9fd" },
    Asset { path: "embeddings/paul.safetensors", file: "paul.safetensors", bytes: 6_833_976, sha256: "940ebd4c051aec0a9f7802f5ba36f3265be68029f5ae01c4b1322d50cfb4e03d" },
];

/// The natural voices on offer: the stored name and the one shown. Each may be used commercially;
/// see Resources/Voice-NOTICE.txt.
pub const VOICES: [(&str, &str); 4] =
    [("alba", "Alba"), ("mary", "Mary"), ("george", "George"), ("paul", "Paul")];
pub const DEFAULT_VOICE: &str = "alba";
/// The stored choice for the Mac's own voice.
pub const MAC_VOICE: &str = "mac";

pub fn sanitized(name: &str) -> String {
    if name == MAC_VOICE || VOICES.iter().any(|(id, _)| *id == name) {
        name.to_string()
    } else {
        DEFAULT_VOICE.to_string()
    }
}

pub fn label(name: &str) -> &'static str {
    VOICES.iter().find(|(id, _)| *id == name).map_or("Mac voice", |(_, label)| label)
}

pub fn download_bytes() -> u64 {
    ASSETS.iter().map(|asset| asset.bytes).sum()
}

// ---------------------------------------------------------------------------
// Where things are
// ---------------------------------------------------------------------------

/// The helper inside the app bundle, or the one named for a development run.
fn helper() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    if let Some(path) = std::env::var_os("MATILDE_VOICE_HELPER").map(PathBuf::from) {
        return path.is_file().then_some(path);
    }
    let exe = std::env::current_exe().ok()?;
    let path = exe.parent()?.parent()?.join("Helpers").join("matilde-voice");
    path.is_file().then_some(path)
}

/// Whether this build can offer the natural voice at all.
pub fn supported() -> bool {
    use std::sync::OnceLock;
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| helper().is_some())
}

fn voices_dir() -> PathBuf {
    let base = crate::workspace::default_store_base();
    base.parent().map(Path::to_path_buf).unwrap_or(base).join("voices")
}

/// What it takes to speak a sentence with a natural voice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Natural {
    helper: PathBuf,
    folder: PathBuf,
    voice: String,
}

/// The chosen natural voice, when it has been downloaded.
pub fn natural(name: &str) -> Option<Natural> {
    if name == MAC_VOICE || download_state() != Download::Ready {
        return None;
    }
    Some(Natural { helper: helper()?, folder: voices_dir().join(FOLDER), voice: name.to_string() })
}

/// The model's settings, with local paths so the helper never looks anything up online.
fn config(folder: &Path) -> String {
    let quoted = |file: &str| {
        serde_json::to_string(&folder.join(file).to_string_lossy()).unwrap_or_default()
    };
    format!(
        r#"weights_path: {weights}
default_temperature: 0.3
replace_characters:
  "\u2019": "'"
  "\u2018": "'"
  "\u201c": '"'
  "\u201d": '"'
flow_lm:
  insert_bos_before_voice: true
  dtype: float32
  flow: {{depth: 6, dim: 512}}
  transformer: {{d_model: 1024, hidden_scale: 4, max_period: 10000, num_heads: 16, num_layers: 6}}
  lookup_table:
    dim: 1024
    n_bins: 4000
    tokenizer: tokenizers
    tokenizer_path: {tokenizer}
mimi:
  dtype: float32
  sample_rate: 24000
  inner_dim: 32
  outer_dim: 512
  channels: 1
  frame_rate: 12.5
  seanet:
    dimension: 512
    channels: 1
    n_filters: 64
    n_residual_layers: 1
    ratios: [6, 5, 4]
    kernel_size: 7
    residual_kernel_size: 3
    last_kernel_size: 3
    dilation_base: 2
    pad_mode: constant
    compress: 2
  transformer:
    d_model: 512
    num_heads: 8
    num_layers: 2
    layer_scale: 0.01
    context: 250
    dim_feedforward: 2048
    input_dimension: 512
    output_dimensions: [512]
  quantizer:
    dimension: 32
    output_dimension: 512
"#,
        weights = quoted("model.safetensors"),
        tokenizer = quoted("tokenizer.json"),
    )
}

// ---------------------------------------------------------------------------
// Download
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Download {
    Absent,
    /// Percent done.
    Running(u8),
    Failed,
    Ready,
}

/// One download for the whole app, whichever window asked for it.
struct Fetch {
    state: Mutex<Option<Download>>,
    done: AtomicU64,
    cancel: AtomicBool,
}

static FETCH: Fetch =
    Fetch { state: Mutex::new(None), done: AtomicU64::new(0), cancel: AtomicBool::new(false) };

pub fn download_state() -> Download {
    let mut state = FETCH.state.lock().unwrap_or_else(|error| error.into_inner());
    match *state {
        None => {
            let ready = voices_dir().join(FOLDER).join(READY_FILE).is_file();
            *state.insert(if ready { Download::Ready } else { Download::Absent })
        }
        Some(Download::Running(_)) => {
            let done = FETCH.done.load(Ordering::Relaxed);
            Download::Running((done * 100 / download_bytes()).min(99) as u8)
        }
        Some(state) => state,
    }
}

fn set_download_state(next: Download) {
    *FETCH.state.lock().unwrap_or_else(|error| error.into_inner()) = Some(next);
}

pub fn start_download() {
    if matches!(download_state(), Download::Running(_) | Download::Ready) {
        return;
    }
    FETCH.cancel.store(false, Ordering::Relaxed);
    FETCH.done.store(0, Ordering::Relaxed);
    set_download_state(Download::Running(0));
    let spawned = thread::Builder::new().name("voice-download".into()).spawn(|| {
        let result = fetch_all(&voices_dir().join(FOLDER), SOURCE, ASSETS, &FETCH.done, &FETCH.cancel);
        set_download_state(match result {
            Ok(()) => Download::Ready,
            Err(_) if FETCH.cancel.load(Ordering::Relaxed) => Download::Absent,
            Err(_) => Download::Failed,
        });
    });
    if spawned.is_err() {
        set_download_state(Download::Failed);
    }
}

pub fn cancel_download() {
    FETCH.cancel.store(true, Ordering::Relaxed);
}

/// Fetch every file that is not there yet and check each against its pinned size and checksum
/// before it gets its real name. Files already checked are kept when a download is tried again.
fn fetch_all(
    folder: &Path,
    source: &str,
    assets: &[Asset],
    done: &AtomicU64,
    cancel: &AtomicBool,
) -> Result<(), String> {
    fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(30))
        .build();
    let mut before = 0;
    for asset in assets {
        let target = folder.join(asset.file);
        let there = fs::metadata(&target).is_ok_and(|meta| meta.len() == asset.bytes);
        if !there {
            let partial = folder.join(format!("{}.part", asset.file));
            let fetched = fetch(&agent, source, asset, &partial, before, done, cancel)
                .and_then(|()| fs::rename(&partial, &target).map_err(|error| error.to_string()));
            if fetched.is_err() {
                let _ = fs::remove_file(&partial);
            }
            fetched?;
        }
        before += asset.bytes;
        done.store(before, Ordering::Relaxed);
    }
    fs::write(folder.join(CONFIG_FILE), config(folder)).map_err(|error| error.to_string())?;
    fs::write(folder.join(READY_FILE), b"").map_err(|error| error.to_string())
}

fn fetch(
    agent: &ureq::Agent,
    source: &str,
    asset: &Asset,
    partial: &Path,
    before: u64,
    done: &AtomicU64,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let response =
        agent.get(&format!("{source}/{}", asset.path)).call().map_err(|error| error.to_string())?;
    let mut reader = response.into_reader().take(asset.bytes + 1);
    let mut file = fs::File::create(partial).map_err(|error| error.to_string())?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 128 * 1024];
    let mut got = 0_u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let read = reader.read(&mut buffer).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        file.write_all(&buffer[..read]).map_err(|error| error.to_string())?;
        got += read as u64;
        done.store(before + got.min(asset.bytes), Ordering::Relaxed);
    }
    file.sync_all().map_err(|error| error.to_string())?;
    let digest: String = hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    if got != asset.bytes || digest != asset.sha256 {
        return Err("the file does not match".into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Language
// ---------------------------------------------------------------------------

/// The natural voice only reads English. Other notes stay with the Mac's voice.
pub fn reads_as_english(text: &str) -> bool {
    const ENGLISH: &[&str] = &[
        "the", "and", "of", "to", "is", "that", "it", "was", "you", "with", "for", "this", "are",
        "not", "have", "my", "be", "but", "they", "what",
    ];
    const OTHERS: &[&str] = &[
        "der", "das", "und", "ist", "nicht", "ich", "ein", "eine", "mit", "auf", "le", "la", "les",
        "et", "est", "une", "des", "que", "pas", "el", "los", "las", "por", "una", "con", "il",
        "che", "di", "non", "het", "een", "van", "niet", "os", "um", "uma", "não", "para",
    ];
    let (mut letters, mut latin) = (0_usize, 0_usize);
    for letter in text.chars().filter(|letter| letter.is_alphabetic()) {
        letters += 1;
        if matches!(letter, 'a'..='z' | 'A'..='Z' | '\u{c0}'..='\u{24f}') {
            latin += 1;
        }
    }
    if letters > 0 && latin * 10 < letters * 8 {
        return false;
    }
    let (mut english, mut others) = (0_usize, 0_usize);
    for word in text.split(|letter: char| !letter.is_alphabetic()).filter(|word| !word.is_empty()) {
        let word = word.to_lowercase();
        if ENGLISH.contains(&word.as_str()) {
            english += 1;
        } else if OTHERS.contains(&word.as_str()) {
            others += 1;
        }
    }
    english >= others
}

// ---------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------

pub struct Utterance {
    pub generation: u64,
    pub text: String,
    /// 1.0 is the voice's own pace.
    pub speed: f32,
    /// None reads with the Mac's voice.
    pub natural: Option<Natural>,
    /// The sentences after this one, prepared while it is being read.
    pub next: Vec<String>,
}

enum Request {
    Speak(Utterance),
    /// Get a sentence ready without reading it.
    Prepare(Natural, String),
    Stop,
    Quit,
}

pub struct Reader {
    requests: Sender<Request>,
    finished: Receiver<u64>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Reader {
    pub fn start() -> Option<Self> {
        let say = say_path()?;
        let (request_tx, request_rx) = mpsc::channel();
        let (finished_tx, finished_rx) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("proof-speech".into())
            .spawn(move || Worker::new(say, finished_tx).run(request_rx))
            .ok()?;
        Some(Self { requests: request_tx, finished: finished_rx, worker: Some(worker) })
    }

    pub fn speak(&self, utterance: Utterance) {
        let _ = self.requests.send(Request::Speak(utterance));
    }

    pub fn prepare(&self, natural: Natural, text: String) {
        let _ = self.requests.send(Request::Prepare(natural, text));
    }

    pub fn stop(&self) {
        let _ = self.requests.send(Request::Stop);
    }

    pub fn take_finished(&self) -> Option<u64> {
        self.finished.try_recv().ok()
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        let _ = self.requests.send(Request::Quit);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub fn say_path() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let path = PathBuf::from("/usr/bin/say");
    path.is_file().then_some(path)
}

/// Identifies one prepared sentence.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Line {
    natural: Natural,
    text: String,
}

struct Job {
    line: Line,
    child: Child,
    sound: thread::JoinHandle<Vec<u8>>,
    started: Instant,
}

enum Output {
    /// Waiting for the helper to finish this sentence.
    Preparing,
    Playing(player::Player),
    Saying(Child),
}

struct Current {
    utterance: Utterance,
    output: Output,
}

/// One long-lived thread owns everything that makes sound or prepares it, so a new sentence, a
/// pause, a close or quitting always silences what is playing before anything else starts.
struct Worker {
    say: PathBuf,
    finished: Sender<u64>,
    current: Option<Current>,
    job: Option<Job>,
    queue: Vec<Line>,
    kept: Vec<(Line, Arc<Vec<u8>>)>,
}

impl Worker {
    fn new(say: PathBuf, finished: Sender<u64>) -> Self {
        Self { say, finished, current: None, job: None, queue: Vec::new(), kept: Vec::new() }
    }

    fn run(mut self, requests: Receiver<Request>) {
        loop {
            let busy = self.current.is_some() || self.job.is_some() || !self.queue.is_empty();
            let request = if busy {
                match requests.recv_timeout(Duration::from_millis(6)) {
                    Ok(request) => Some(request),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => Some(Request::Quit),
                }
            } else {
                Some(requests.recv().unwrap_or(Request::Quit))
            };
            match request {
                Some(Request::Speak(utterance)) => self.speak(utterance),
                Some(Request::Prepare(natural, text)) => {
                    let line = Line { natural, text };
                    if !self.is_kept(&line) {
                        self.queue = vec![line];
                    }
                }
                Some(Request::Stop) => {
                    self.silence();
                    self.queue.clear();
                    self.drop_job();
                }
                Some(Request::Quit) => {
                    self.silence();
                    self.drop_job();
                    return;
                }
                None => {}
            }
            self.advance_job();
            self.advance_current();
        }
    }

    fn silence(&mut self) {
        if let Some(current) = self.current.take() {
            match current.output {
                Output::Preparing => {}
                Output::Playing(player) => player.stop(),
                Output::Saying(mut child) => end(&mut child),
            }
        }
    }

    fn drop_job(&mut self) {
        if let Some(mut job) = self.job.take() {
            end(&mut job.child);
        }
    }

    fn is_kept(&self, line: &Line) -> bool {
        self.kept.iter().any(|(kept, _)| kept == line)
    }

    fn speak(&mut self, utterance: Utterance) {
        self.silence();
        self.queue.clear();
        let Some(natural) = utterance.natural.clone() else {
            self.drop_job();
            self.say(utterance);
            return;
        };
        let line = Line { natural: natural.clone(), text: utterance.text.clone() };
        // Work for a sentence that is no longer next would only hold this one up.
        if self.job.as_ref().is_some_and(|job| job.line != line) && !self.is_kept(&line) {
            self.drop_job();
        }
        self.queue.push(line);
        self.queue
            .extend(utterance.next.iter().map(|text| Line { natural: natural.clone(), text: text.clone() }));
        self.current = Some(Current { utterance, output: Output::Preparing });
    }

    fn say(&mut self, utterance: Utterance) {
        match spawn_say(&self.say, &utterance.text, utterance.speed) {
            Some(child) => self.current = Some(Current { utterance, output: Output::Saying(child) }),
            None => {
                let _ = self.finished.send(utterance.generation);
            }
        }
    }

    /// Collect a finished sentence and start on the next one that is wanted.
    fn advance_job(&mut self) {
        if let Some(job) = &self.job {
            let late = job.started.elapsed() > SYNTHESIS_LIMIT;
            if !job.sound.is_finished() && !late {
                return;
            }
            let mut job = self.job.take().expect("checked above");
            if late {
                end(&mut job.child);
            }
            let ok = job.child.wait().is_ok_and(|status| status.success());
            let sound = job.sound.join().unwrap_or_default();
            match repaired_wav(sound).filter(|_| ok) {
                Some(sound) => {
                    self.kept.push((job.line, Arc::new(sound)));
                    if self.kept.len() > KEPT {
                        self.kept.remove(0);
                    }
                }
                None => self.fall_back(&job.line),
            }
        }
        while self.job.is_none() && !self.queue.is_empty() {
            let line = self.queue.remove(0);
            if self.is_kept(&line) {
                continue;
            }
            match spawn_helper(&line) {
                Some(job) => self.job = Some(job),
                None => self.fall_back(&line),
            }
        }
    }

    /// The natural voice could not read this sentence: if it is the one being waited for, the
    /// Mac's voice reads it, so reading never stalls.
    fn fall_back(&mut self, line: &Line) {
        let waiting = self.current.as_ref().is_some_and(|current| {
            matches!(current.output, Output::Preparing) && current.utterance.text == line.text
        });
        if waiting {
            let current = self.current.take().expect("checked above");
            self.say(current.utterance);
        }
    }

    fn advance_current(&mut self) {
        let Some(current) = self.current.as_mut() else { return };
        let done = match &mut current.output {
            Output::Preparing => {
                let sound = self
                    .kept
                    .iter()
                    .find(|(line, _)| {
                        line.text == current.utterance.text
                            && Some(&line.natural) == current.utterance.natural.as_ref()
                    })
                    .map(|(_, sound)| sound.clone());
                let Some(sound) = sound else { return };
                match player::Player::play(&sound, current.utterance.speed) {
                    Some(player) => {
                        current.output = Output::Playing(player);
                        false
                    }
                    None => {
                        let current = self.current.take().expect("checked above");
                        self.say(current.utterance);
                        return;
                    }
                }
            }
            Output::Playing(player) => !player.is_playing(),
            Output::Saying(child) => !matches!(child.try_wait(), Ok(None)),
        };
        if done {
            let current = self.current.take().expect("checked above");
            let _ = self.finished.send(current.utterance.generation);
        }
    }
}

fn end(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn spawn_say(path: &Path, text: &str, speed: f32) -> Option<Child> {
    /// Words per minute at 1×.
    const PACE: f32 = 175.0;
    let mut child = Command::new(path)
        .arg("-r")
        .arg(((PACE * speed).round().max(60.0) as u32).to_string())
        .args(["-f", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(text.as_bytes());
        let _ = stdin.write_all(b"\n");
    }
    Some(child)
}

fn spawn_helper(line: &Line) -> Option<Job> {
    let folder = &line.natural.folder;
    let mut child = Command::new(&line.natural.helper)
        .args(["generate", "--quiet", "--quantize", "--text", "-", "--output-path", "-"])
        .arg("--config")
        .arg(folder.join(CONFIG_FILE))
        .arg("--voice")
        .arg(folder.join(format!("{}.safetensors", line.natural.voice)))
        // Everything it needs is local; make sure it never tries anything else.
        .env("HF_HUB_OFFLINE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(line.text.as_bytes());
    }
    let mut stdout = child.stdout.take()?;
    let sound = thread::spawn(move || {
        let mut sound = Vec::new();
        let _ = stdout.read_to_end(&mut sound);
        sound
    });
    Some(Job { line: line.clone(), child, sound, started: Instant::now() })
}

/// A WAV streamed to a pipe cannot know its own length; write the real one into the header.
fn repaired_wav(mut wav: Vec<u8>) -> Option<Vec<u8>> {
    if wav.len() < 12 || &wav[..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return None;
    }
    let total = u32::try_from(wav.len() - 8).ok()?;
    let mut at = 12;
    while at + 8 <= wav.len() {
        if &wav[at..at + 4] == b"data" {
            let length = u32::try_from(wav.len() - at - 8).ok()?;
            if length == 0 {
                return None;
            }
            wav[at + 4..at + 8].copy_from_slice(&length.to_le_bytes());
            wav[4..8].copy_from_slice(&total.to_le_bytes());
            return Some(wav);
        }
        let size = u32::from_le_bytes(wav[at + 4..at + 8].try_into().ok()?) as usize;
        at = at.checked_add(8 + size + size % 2)?;
    }
    None
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod player {
    use std::ffi::c_void;
    use std::ptr;

    use rune_objc::foundation::NSString;
    use rune_objc::retained::autoreleasepool;
    use rune_objc::runtime::{AnyObject, BOOL, from_objc_bool, objc_bool};
    use rune_objc::sel::lookup_class;
    use rune_objc::{Retained, class, msg_send};

    /// AVAudioPlayer: changes pace without changing pitch and stops at once.
    pub struct Player(Retained<AnyObject>);

    impl Player {
        pub fn play(wav: &[u8], speed: f32) -> Option<Self> {
            autoreleasepool(|| unsafe {
                if lookup_class(c"AVAudioPlayer").is_none() {
                    let path = NSString::from_str("/System/Library/Frameworks/AVFoundation.framework");
                    let bundle: *mut AnyObject =
                        msg_send![class!(NSBundle), bundleWithPath: path.as_objc_ptr()];
                    if bundle.is_null() {
                        return None;
                    }
                    let _: BOOL = msg_send![bundle, load];
                }
                let class = lookup_class(c"AVAudioPlayer")?;
                let data: *mut AnyObject = msg_send![
                    class!(NSData),
                    dataWithBytes: wav.as_ptr().cast::<c_void>(),
                    length: wav.len()
                ];
                let alloc: *mut AnyObject = msg_send![class, alloc];
                let made: *mut AnyObject = msg_send![
                    alloc,
                    initWithData: data,
                    error: ptr::null_mut::<*mut AnyObject>()
                ];
                let player = Retained::from_retained(made)?;
                let _: () = msg_send![player.as_ptr(), setEnableRate: objc_bool(true)];
                let _: () = msg_send![player.as_ptr(), setRate: speed];
                if super::MUTED.load(super::Ordering::Relaxed) {
                    let _: () = msg_send![player.as_ptr(), setVolume: 0.0_f32];
                }
                let started: BOOL = msg_send![player.as_ptr(), play];
                from_objc_bool(started).then_some(Self(player))
            })
        }

        pub fn is_playing(&self) -> bool {
            let playing: BOOL = unsafe { msg_send![self.0.as_ptr(), isPlaying] };
            from_objc_bool(playing)
        }

        pub fn stop(&self) {
            let _: () = unsafe { msg_send![self.0.as_ptr(), stop] };
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod player {
    pub struct Player;

    impl Player {
        pub fn play(_wav: &[u8], _speed: f32) -> Option<Self> {
            None
        }

        pub fn is_playing(&self) -> bool {
            false
        }

        pub fn stop(&self) {}
    }
}

/// `Matilde\ Beta --voice-selftest [voice]`: read two sentences silently with the downloaded voice, fetching it
/// first if needed, and print how long the first sound took. For checking a built app, never used by it.
pub fn self_test(voice: &str) -> bool {
    if !supported() {
        println!("voice-selftest: no helper");
        return false;
    }
    MUTED.store(true, Ordering::Relaxed);
    start_download();
    while matches!(download_state(), Download::Running(_)) {
        thread::sleep(Duration::from_millis(200));
    }
    let (Some(natural), Some(reader)) = (natural(&sanitized(voice)), Reader::start()) else {
        println!("voice-selftest: {:?}", download_state());
        return false;
    };
    let lines = ["The first draft is where you find out what you think.", "It will be clumsy, and that\u{2019}s fine."];
    for (index, line) in lines.iter().enumerate() {
        let started = Instant::now();
        let next = lines[index + 1..].iter().map(|line| line.to_string()).collect();
        reader.speak(Utterance {
            generation: index as u64,
            text: line.to_string(),
            speed: 1.0,
            natural: Some(natural.clone()),
            next,
        });
        while reader.take_finished().is_none() {
            if started.elapsed() > Duration::from_secs(40) {
                println!("voice-selftest: no end after {index}");
                return false;
            }
            thread::sleep(Duration::from_millis(5));
        }
        println!("voice-selftest: sentence {index} took {} ms", started.elapsed().as_millis());
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_english_notes_get_the_natural_voice() {
        assert!(reads_as_english("The first draft is where you find out what you think."));
        assert!(reads_as_english("Milk, eggs, bread"));
        assert!(!reads_as_english("Ich weiß nicht, was das ist, und es ist mir auch egal."));
        assert!(!reads_as_english("Je ne sais pas, la maison est grande et les murs aussi."));
        assert!(!reads_as_english("Това е моята бележка за утре."));
        assert!(!reads_as_english("今日は書きます。"));
    }

    #[test]
    fn an_unknown_voice_falls_back_to_the_first() {
        assert_eq!(sanitized("george"), "george");
        assert_eq!(sanitized("mac"), "mac");
        assert_eq!(sanitized("someone"), DEFAULT_VOICE);
        assert_eq!(label("mac"), "Mac voice");
        assert_eq!(label("mary"), "Mary");
        for (id, _) in VOICES {
            assert!(ASSETS.iter().any(|asset| asset.file == format!("{id}.safetensors")));
        }
    }

    #[test]
    fn a_streamed_wav_gets_its_real_length() {
        let mut wav = b"RIFF\xff\xff\xff\xffWAVEfmt \x04\0\0\0abcddata\xff\xff\xff\xff".to_vec();
        wav.extend([1, 2, 3, 4]);
        let repaired = repaired_wav(wav.clone()).unwrap();
        assert_eq!(repaired[4..8], (wav.len() as u32 - 8).to_le_bytes());
        assert_eq!(repaired[wav.len() - 8..wav.len() - 4], 4_u32.to_le_bytes());
        wav.truncate(wav.len() - 4);
        assert_eq!(repaired_wav(wav), None, "no sound");
        assert_eq!(repaired_wav(b"nothing".to_vec()), None);
    }

    /// A tiny server that answers every request with the same bytes.
    fn serve(body: &'static [u8], requests: usize) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            for _ in 0..requests {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.read(&mut [0; 2048]);
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(body);
            }
        });
        format!("http://{address}")
    }

    const HELLO: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

    #[test]
    fn a_download_is_only_ready_when_every_file_matches() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("voice");
        let (done, cancel) = (AtomicU64::new(0), AtomicBool::new(false));
        let good = [Asset { path: "a/x", file: "x", bytes: 5, sha256: HELLO }];
        fetch_all(&folder, &serve(b"hello", 1), &good, &done, &cancel).unwrap();
        assert!(folder.join(READY_FILE).is_file());
        assert_eq!(fs::read(folder.join("x")).unwrap(), b"hello");
        assert_eq!(done.load(Ordering::Relaxed), 5);

        let folder = temp.path().join("tampered");
        assert!(fetch_all(&folder, &serve(b"hellO", 1), &good, &done, &cancel).is_err());
        assert!(!folder.join(READY_FILE).exists());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0, "nothing unchecked is left behind");

        cancel.store(true, Ordering::Relaxed);
        assert!(fetch_all(&folder, &serve(b"hello", 1), &good, &done, &cancel).is_err());
        assert!(!folder.join(READY_FILE).exists());
    }

    #[cfg(unix)]
    #[test]
    fn the_helper_only_gets_local_paths() {
        let config = config(Path::new("/Users/someone/Library/Application Support/Matilde"));
        assert!(!config.contains("hf://") && !config.contains("http"));
        assert!(config.contains("\"/Users/someone/Library/Application Support/Matilde/model.safetensors\""));
    }

    /// Needs the helper (MATILDE_TTS) and a downloaded folder (MATILDE_TTS_FOLDER).
    #[test]
    #[ignore]
    fn the_real_helper_speaks_from_local_files() {
        let folder = PathBuf::from(std::env::var_os("MATILDE_TTS_FOLDER").unwrap());
        fs::write(folder.join(CONFIG_FILE), config(&folder)).unwrap();
        let line = Line {
            natural: Natural {
                helper: std::env::var_os("MATILDE_TTS").unwrap().into(),
                folder,
                voice: "alba".into(),
            },
            text: "The first draft is where you find out what you think.".into(),
        };
        let mut job = spawn_helper(&line).unwrap();
        let wav = repaired_wav(job.sound.join().unwrap()).unwrap();
        assert!(job.child.wait().unwrap().success());
        assert!(wav.len() > 24_000 * 2, "more than a second of sound: {}", wav.len());
    }
}
