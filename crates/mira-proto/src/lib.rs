//! Application-level messages carried over a `mira-link` session.

use serde::{Deserialize, Serialize};

// ---- phone -> daemon ------------------------------------------------------

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
// Wire format: postcard, which numbers enum variants by position. Only ever
// ADD variants at the END of ClientMsg/ServerMsg (an app and a PC a version
// apart must still understand each other); the `wire_order` test pins it.
pub enum ClientMsg {
    Hello {
        device_name: String,
        platform: String,
        app_version: String,
        screen: (u32, u32),
        /// "phone" or "tablet": picks which layout the daemon sends.
        form: String,
    },
    /// Round-trip test; the daemon echoes it back unchanged.
    Echo {
        n: u64,
        sent_us: u64,
    },
    /// Finger down / up on a tile. Down/up are separate so push-to-talk and
    /// held keys work.
    Press {
        tile: String,
    },
    Release {
        tile: String,
    },
    /// Slider moved, 0.0..=1.0.
    Slider {
        tile: String,
        value: f32,
    },
    Media(MediaCmd),
    /// Mixer row changed. `target` as in [`AudioStream::id`].
    SetVolume {
        target: String,
        volume: f32,
    },
    SetMute {
        target: String,
        mute: bool,
    },
    /// Touchpad / keyboard mode.
    Input(InputMsg),
    /// Edit this device's layout (iOS-style edit mode on the phone).
    Edit(LayoutEdit),
    /// Change a checklist.
    Note(NoteOp),
    /// The phone starts sending a media stream as datagrams on `stream`.
    MediaOpen {
        stream: u8,
        kind: MediaKind,
    },
    MediaClose {
        stream: u8,
    },
    /// Which media players are open (answered with [`ServerMsg::Players`]).
    Players,
    /// Control this player (its id from [`PlayerInfo`]) from now on.
    MediaSelect {
        player: String,
    },
    /// Make an output/input (`out:…` / `in:…`) the PC's default.
    SetDefaultAudio {
        target: String,
    },
    /// Ask for (or stop) the PC's audio output on stream [`STREAM_PC_AUDIO`].
    PcAudio {
        on: bool,
    },
    /// Over USB: "trust this device key for Wi-Fi". Ignored on other paths.
    RegisterDevice {
        pubkey: Vec<u8>,
        name: String,
    },
    /// PC quick actions (lock, display) from the phone's quick screen.
    System {
        cmd: SystemCmd,
    },
    /// Details for one AI session (agents, worktrees, activity…).
    AiDetail {
        session: String,
    },
    /// A feed item was tapped (its `tap` string).
    FeedTap {
        feed: String,
        tap: String,
    },
    SetWorldCities {
        cities: Vec<String>,
    },
    /// A piece of the offered app update (see [`ServerMsg::AppUpdate`]).
    ApkChunk {
        offset: u64,
    },
    /// Replace the world clock cities (saved on the PC, sent to every phone).
    /// Phone health, every few minutes (logged on the PC for soak tests).
    /// Whether a screen showing PC stats is visible (stats are only sampled
    /// and sent while one is).
    WatchStats {
        on: bool,
    },
    Vitals {
        /// 0-100, or -1 if unknown.
        battery: i32,
        charging: bool,
        /// The app's resident memory, MB.
        rss_mb: u32,
        /// "usb", "wifi", "remote"…
        path: String,
    },
    /// A visualizer is on screen: send [`ServerMsg::Levels`] (or stop).
    WatchLevels {
        on: bool,
    },
    /// Claude usage limits are on screen: fetch them (only then; Anthropic
    /// rate-limits the usage endpoint).
    WatchQuota {
        on: bool,
    },
    /// The phone's answer to an [`AgentAsk`] (by its `id`). Only taken from
    /// a paired phone's link.
    AgentAnswer {
        id: String,
        answer: AgentAnswer,
    },
    /// Someone touched the card of [`AgentAsk`] `id` (a tap, a scroll,
    /// typing). Since 1.14 a new ask waits only a short glance on the phone
    /// ("phone first"); this keeps it there, with two minutes per question
    /// from then on. (1.13.1–1.13.x ignored it; before that it meant the
    /// same as now.)
    AgentSeen {
        id: String,
    },
    /// "Open on PC" on the phone: bring ask `id`'s terminal to the front.
    /// The ask keeps waiting (the phone hands it back with
    /// [`AgentAnswer::OpenOnPc`] a moment later, unless the card is
    /// brought back).
    AgentFocus {
        id: String,
    },
    /// Deprecated (1.13): a no-op. It was the PC's "Offline (no internet)"
    /// switch (1.11–1.12); the PC now always has the internet and the phone
    /// is the side that never goes online. Kept so the variant indices after
    /// it don't move (postcard is positional).
    SetOffline {
        on: bool,
    },
    /// Settings → Music services → Connect (`id` of a [`MusicService`]).
    /// Cider: reads its API token from Cider's own settings and saves it.
    MusicConnect {
        id: String,
    },
    /// The phone needs a cover it was shown (a queue item's `image`, a
    /// `NowPlaying::art_key`) but hasn't got the bytes of: the PC fetches it
    /// and answers with [`ServerMsg::Art`]. The phone never fetches images
    /// itself (it never goes online).
    WantArt {
        key: String,
    },
    /// Where the user is in a multi-question ask (`step`: the question on
    /// screen, == the number of questions for the review) and what they
    /// picked so far, per question text. Sent on every move: the PC starts
    /// that step's own countdown, shows it in the terminal's status line,
    /// and keeps the answers if the time runs out (see [`AgentStep`]).
    AgentProgress {
        id: String,
        step: u32,
        answers: Vec<(String, String)>,
    },
    /// Settings → Widgets → AI questions: where Claude Code's questions go
    /// ("both" | "phone_first" | "terminal" | "phone"). `profile` empty:
    /// the default for every profile; else that profile's own, where an
    /// empty `route` drops it (the default applies again).
    SetAskRoute {
        profile: String,
        route: String,
    },
    /// Last log lines of a dev task / container / service
    /// (`task:<id>`, `docker:<name>`, `service:user:<unit>`…), answered
    /// with [`ServerMsg::Logs`]. `follow` keeps them coming while they
    /// change; `follow: false` (any source) stops that.
    Logs {
        source: String,
        follow: bool,
    },
    /// The phone's user cancelled a pending pairing (see
    /// [`ServerMsg::PairPending`]): the PC drops the request.
    PairCancel,
    /// File sharing, phone side (see [`FileMsg`]).
    File(FileMsg),
    /// The phone's user forgot this PC: the PC removes the phone too (it
    /// has to pair again with a code), then the session closes.
    Unpair,
    /// Gives an AI session on the PC work, answered with
    /// [`ServerMsg::AiSteered`]. The PC refuses it unless its user switched
    /// this on.
    AiSteer(AiSteer),
    /// The phone's notifications (opt-in on the phone, see
    /// [`PhoneNotif`]). Sent only to a PC that said
    /// [`ServerMsg::Continuity`] in this session.
    PhoneNotif(PhoneNotif),
    /// What this phone can do for the PC, said once the PC said
    /// [`ServerMsg::Continuity`].
    PhoneCan(PhoneCaps),
    /// The ringing [`ServerMsg::Ring`] asked for ended on the phone.
    RingEnded,
    /// A button of a PC notification ([`NotifControl`]): `act` is "dismiss",
    /// "reply" (with `text`), or a [`NotifButton::key`].
    NotifAct {
        id: u64,
        act: String,
        text: String,
    },
    /// Speech for the PC to write down ([`ServerMsg::Speech`]): "start",
    /// then s16le mono sound at `rate` on [`STREAM_DICTATION`], then "stop"
    /// (answered with [`ServerMsg::Dictated`]) or "cancel".
    Dictate {
        id: u32,
        op: String,
        rate: u32,
    },
}

/// See [`ClientMsg::PhoneCan`].
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct PhoneCaps {
    /// It rings when asked ([`ServerMsg::Ring`]).
    pub ring: bool,
}

/// What can be done from the phone with a notification on the PC now.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct NotifControl {
    /// The PC's own number for it ([`ClientMsg::NotifAct`]).
    pub id: u64,
    /// Which [`PcNotification`] it is: the one with this app, title and time.
    pub app: String,
    pub title: String,
    pub time: u64,
    /// Its buttons, only where the PC can really press them.
    pub buttons: Vec<NotifButton>,
    /// It takes a typed reply.
    pub reply: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct NotifButton {
    pub key: String,
    pub label: String,
}

/// See [`ClientMsg::AiSteer`].
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AiSteer {
    /// New for each request: the PC does one id once.
    pub id: String,
    /// "send" (the next message), "stop", or "start" (a new session).
    pub op: String,
    /// The session (`send`, `stop`) or the [`AiProject`] (`start`).
    pub target: String,
    pub text: String,
}

/// What phones may do with AI sessions now.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AiSteering {
    /// Switched on in the PC's panel.
    pub on: bool,
    /// Where a task can start.
    pub projects: Vec<AiProject>,
    /// The sessions the PC can tell about: open OpenCode ones, and those
    /// the phone asked about with [`ClientMsg::AiDetail`].
    pub sessions: Vec<AiTarget>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AiProject {
    pub id: String,
    pub name: String,
    /// "claude" or "opencode".
    pub tool: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AiTarget {
    pub id: String,
    pub tool: String,
    pub title: String,
    pub send: bool,
    pub stop: bool,
    /// Why not, in words for the user.
    pub why: String,
}

/// The phone's own notifications, for the PC's desktop (phone ->
/// PC). Opt-in on the phone (Android's notification access plus Mira's
/// switch), filtered there per app; the PC caps and rate-limits them again.
///
/// Wire format: postcard numbers variants by position; ADD only at the END.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum PhoneNotif {
    /// Everything showing now (sent once the PC said
    /// [`ServerMsg::Continuity`], and again whenever the phone's switch or
    /// app list changes): replaces what the PC had from this phone.
    Active(Vec<PhoneNotification>),
    /// A notification was posted or updated (same `key`: replaces it).
    Posted(PhoneNotification),
    /// It's gone from the phone (swiped, read, cancelled by its app).
    Removed { key: String },
}

/// One notification on the phone.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct PhoneNotification {
    /// Android's key (`StatusBarNotification.getKey()`): names it for
    /// updates, removal and dismissing from the PC.
    pub key: String,
    /// The app's package ("com.whatsapp").
    pub package: String,
    /// The app's name as the phone shows it ("WhatsApp").
    pub app: String,
    pub title: String,
    pub text: String,
    /// When it was posted, Unix milliseconds (the phone's clock).
    pub time: u64,
    /// Android's category ("call", "msg", "email", "event", "alarm"… or
    /// empty): incoming calls are "call", texts "msg".
    pub category: String,
    /// The user may dismiss it (not ongoing): the PC offers "dismiss".
    pub clearable: bool,
    /// Its buttons the PC may press (at most 3; calls: Answer / Decline or
    /// Hang up), see [`ServerMsg::PhoneNotifAction`].
    #[serde(default)]
    pub actions: Vec<PhoneNotifAction>,
}

/// One of a phone notification's buttons ("Reply", "Mark as read",
/// "Answer"…).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct PhoneNotifAction {
    /// The phone's own number for it (its place in Android's
    /// `Notification.actions`, or 100+ for a call's system buttons): handed
    /// back unchanged in [`ServerMsg::PhoneNotifAction`].
    pub index: u8,
    /// Its label, plain text.
    pub title: String,
    /// It takes typed text (a RemoteInput: "Reply").
    #[serde(default)]
    pub input: bool,
}

/// What the PC takes from this phone, said once per session (after
/// [`ServerMsg::Welcome`]); a PC that never says it is older and the phone
/// sends it no [`ClientMsg::PhoneNotif`].
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct ContinuityCaps {
    /// It takes [`ClientMsg::PhoneNotif`].
    pub notifications: bool,
    /// It may send [`ServerMsg::PhoneNotifDismiss`] and
    /// [`ServerMsg::Clipboard`].
    pub dismiss: bool,
    pub clipboard: bool,
}

/// File and text sharing, either way (phone -> PC in [`ClientMsg::File`],
/// PC -> phone in [`ServerMsg::File`]). Only trusted (paired) sessions
/// exchange these. `id` is picked by the sender of the file and names the
/// transfer in both directions (the receiver keys its transfers by the
/// sender's ids, separately from its own outgoing ones).
///
/// A transfer: `Offer` -> `Accept { offset }` (or `Decline`) -> `Chunk`s
/// from `offset` on the link's bulk lane (lower priority than everything
/// else), each window acknowledged with `Ack` -> `Done` (on the bulk lane
/// too, so it follows the last chunk) -> `Finished`. After the link drops
/// and comes back (a new session), the sender offers the same `id` again
/// and the receiver answers with how much it has (`Accept { offset }`): the
/// transfer resumes there. Either side may stop it: `Cancel` (sender) or
/// `Decline` (receiver), at any time.
///
/// Wire format: postcard numbers variants by position; ADD only at the END.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum FileMsg {
    /// Both ends say this once per session (the other end can share files).
    /// `max_size`: the largest file this end accepts (bytes).
    Ready { max_size: u64 },
    /// "I'd like to send you this file" (or resume it, same `id`).
    Offer { id: u64, name: String, size: u64, mime: String },
    /// Receiver: send from `offset` (0 = from the start; more = resume).
    Accept { id: u64, offset: u64 },
    /// Receiver: no (or no more): too big, no space, declined, cancelled.
    Decline { id: u64, reason: String },
    /// Sender: `data` at `offset` (bulk lane).
    Chunk { id: u64, offset: u64, data: bytes::Bytes },
    /// Receiver: everything before `offset` is written (flow control: the
    /// sender keeps a bounded window ahead of it).
    Ack { id: u64, offset: u64 },
    /// Sender: that was all; the SHA-256 of the whole file (bulk lane).
    Done { id: u64, sha256: [u8; 32] },
    /// Receiver: verified and saved (`ok`), or not (`reason`).
    Finished { id: u64, ok: bool, reason: String },
    /// Sender: stop, the transfer is off.
    Cancel { id: u64, reason: String },
    /// A text or link (the PC copies it to its clipboard); no transfer.
    Text { id: u64, text: String },
}

/// How the phone answered an AI agent's question.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum AgentAnswer {
    Allow,
    Deny,
    /// Allow, and keep allowing this kind of call (the agent's own
    /// suggestion, e.g. a permission rule).
    AlwaysAllow,
    /// Picked labels or typed text, per question text.
    Answers(Vec<(String, String)>),
    /// Plan approval.
    Approve,
    KeepPlanning,
    /// Show the question in the terminal instead (and focus it if we can).
    OpenOnPc,
    /// Deny, telling the agent what to do instead.
    DenyWith(String),
    /// Allow and add the agent's suggestion at this index (an
    /// [`AgentScope::index`]).
    AlwaysAllowAt(u32),
    /// Plan approval, then accept file edits without asking.
    ApproveAcceptEdits,
    /// Keep planning, with what to change.
    KeepPlanningWith(String),
}

/// Datagram stream ids.
pub const STREAM_MIC: u8 = 1;
pub const STREAM_CAMERA: u8 = 2;
pub const STREAM_PC_AUDIO: u8 = 3;
pub const STREAM_DICTATION: u8 = 4;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum MediaKind {
    /// Signed 16-bit little-endian PCM.
    Mic { rate: u32, channels: u8 },
    /// Annex-B H.264 (SPS/PPS repeated before key frames).
    Camera { width: u32, height: u32, fps: u32 },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum NoteOp {
    Toggle { note: String, index: u32 },
    Add { note: String, text: String },
    Remove { note: String, index: u32 },
    ClearDone { note: String },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct Note {
    pub id: String,
    pub title: String,
    pub items: Vec<NoteItem>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct NoteItem {
    pub text: String,
    #[serde(default)]
    pub done: bool,
}

/// Layout edits from the phone. The daemon applies them, saves the config
/// and sends the new layout to every device using it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum LayoutEdit {
    /// New positions/sizes for tiles on a page (after a drag or resize).
    Place {
        page: String,
        tiles: Vec<TilePlace>,
    },
    /// Add a control from the catalog; `at` = top-left cell, or first free spot.
    Add {
        page: String,
        catalog: String,
        at: Option<(u8, u8)>,
    },
    Remove {
        tile: String,
    },
    AddPage {
        name: String,
    },
    RemovePage {
        page: String,
    },
    RenamePage {
        page: String,
        name: String,
    },
    /// Move a page to a new index.
    MovePage {
        page: String,
        index: u8,
    },
    /// Apps that auto-show this page when focused (empty = never).
    SetPageApps {
        page: String,
        apps: Vec<String>,
    },
    /// Move a tile to another page (first free spot that fits).
    MoveToPage {
        tile: String,
        page: String,
    },
    /// Change a tile's label.
    SetLabel {
        tile: String,
        label: String,
    },
    /// Put back the tile removed last (with its actions).
    UndoRemove,
    /// A new page under `parent` (reached by swiping up on it).
    AddPageBelow {
        name: String,
        parent: String,
    },
    /// Show a weather or music widget another way (weather: "weather",
    /// "sky", "sun", "hourly", "week", "text"; music: "player", "vinyl",
    /// "visualizer", "lyrics", "upnext").
    SetView {
        tile: String,
        view: String,
    },
    /// Edit mode opened: start a fresh undo history.
    BeginEdit,
    /// Step back / forward through this edit session's changes.
    Undo,
    Redo,
    /// Add a widget from the catalog at an exact spot and size (the phone
    /// checked it's free).
    AddAt {
        page: String,
        catalog: String,
        x: u8,
        y: u8,
        w: u8,
        h: u8,
    },
    /// Several edits applied as one change (one undo step).
    Batch {
        #[serde(deserialize_with = "shallow_edits")]
        edits: Vec<LayoutEdit>,
    },
    /// Several edits that finish the change before them (no undo step of
    /// their own): a widget carried onto the screen made for it.
    Join {
        #[serde(deserialize_with = "shallow_edits")]
        edits: Vec<LayoutEdit>,
    },
}

/// How deep [`LayoutEdit::Batch`] / [`LayoutEdit::Join`] may nest. Postcard
/// has no recursion limit, and each level costs a couple of bytes: without
/// this, one small message could overflow the PC's stack.
pub const MAX_EDIT_DEPTH: u8 = 4;

thread_local!(static EDIT_DEPTH: std::cell::Cell<u8> = const { std::cell::Cell::new(0) });

fn shallow_edits<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<LayoutEdit>, D::Error> {
    EDIT_DEPTH.with(|c| {
        if c.get() >= MAX_EDIT_DEPTH {
            return Err(serde::de::Error::custom("edits nested too deep"));
        }
        c.set(c.get() + 1);
        let r = <Vec<LayoutEdit> as Deserialize>::deserialize(d);
        c.set(c.get() - 1);
        r
    })
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct TilePlace {
    pub tile: String,
    pub x: u8,
    pub y: u8,
    pub w: u8,
    pub h: u8,
}

/// Remote mouse and keyboard. Applied on the PC in the order sent.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum InputMsg {
    /// Relative pointer motion in PC pixels (acceleration applied on the phone).
    Move { dx: i32, dy: i32 },
    /// 0 = left, 1 = right, 2 = middle.
    Button { button: u8, down: bool },
    /// Wheel notches; positive `dy` scrolls up, positive `dx` right.
    Scroll { dx: i32, dy: i32 },
    /// A named key (see `mira_platform::keys`), e.g. "enter", "ctrl".
    Key { key: String, down: bool },
    /// Combo tap, e.g. "ctrl+c".
    Combo(String),
    /// Type text as-is.
    Text(String),
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemCmd {
    Lock,
    DisplayOff,
    DisplayOn,
    /// Do not disturb on the PC (silence notifications).
    DndOn,
    DndOff,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum MediaCmd {
    PlayPause,
    Play,
    Pause,
    Next,
    Previous,
    /// Absolute position in milliseconds.
    Seek(u64),
    Shuffle(bool),
    /// 0 off, 1 the track, 2 the playlist.
    Repeat(u8),
    /// Save (or unsave) the playing song in the service's library.
    Like(bool),
}

// ---- daemon -> phone ------------------------------------------------------

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum ServerMsg {
    Welcome {
        daemon_version: String,
        host: String,
        os: String,
        /// Wi-Fi addresses of the PC (`ws://192.168.1.5:7701/link`). The
        /// phone learns them over USB so unplugging can fail over to Wi-Fi
        /// with no setup. Empty when the daemon doesn't accept LAN phones.
        lan_urls: Vec<String>,
        /// The PC's static public key (Noise). The phone remembers it to
        /// connect over Wi-Fi with encryption.
        pubkey: Vec<u8>,
    },
    Echo {
        n: u64,
        sent_us: u64,
    },
    Toast {
        text: String,
    },
    Layout(Layout),
    TileState {
        tile: String,
        state: TileState,
    },
    NowPlaying(Option<NowPlaying>),
    Players {
        list: Vec<PlayerInfo>,
        /// Id of the one being controlled.
        current: String,
    },
    Audio(AudioState),
    Stats(SysStats),
    /// The app focused on the PC changed.
    Focus(Option<FocusInfo>),
    /// Switch to this screen (its `apps` matched the focused app).
    ShowPage {
        page: String,
    },
    /// Controls the phone can add in edit mode.
    Catalog(Vec<CatalogEntry>),
    /// A media stream started or failed on the PC (`detail` says where it
    /// went, e.g. "Mira Phone Mic", or why it failed).
    MediaStatus {
        stream: u8,
        ok: bool,
        detail: String,
    },
    /// PC audio follows on [`STREAM_PC_AUDIO`] as s16le PCM in this format.
    PcAudioFormat {
        rate: u32,
        channels: u8,
    },
    /// An edit was refused (e.g. no room); the layout is unchanged.
    EditRejected {
        reason: String,
    },
    /// AI coding sessions and usage.
    Ai(AiOverview),
    /// Reply to `ClientMsg::AiDetail`.
    AiDetail(AiSessionDetail),
    /// A desktop notification on the PC.
    Notification(PcNotification),
    /// Recent notifications (on connect).
    Notifications(Vec<PcNotification>),
    /// All checklists (sent on connect and on every change).
    Notes(Vec<Note>),
    /// Latest weather (None = no location set yet).
    Weather(Option<WeatherInfo>),
    /// One list feed (calendar, GitHub, play queue, streams…), sent on
    /// connect and whenever it changes.
    Feed {
        id: String,
        feed: Feed,
    },
    /// Cover image (JPEG/PNG) for a `NowPlaying::art_key`.
    Art {
        key: String,
        bytes: Vec<u8>,
    },
    /// The PC's do-not-disturb (None: this PC has no way to toggle it).
    Dnd {
        on: Option<bool>,
    },
    /// World clock cities (IANA names), from the PC's config.
    WorldCities {
        cities: Vec<String>,
    },
    /// A new version of the app is ready on the PC (installs without adb;
    /// the phone asks for it piece by piece with [`ClientMsg::ApkChunk`]).
    AppUpdate {
        version: String,
        size: u64,
        sha256: String,
    },
    /// Part of the update: `bytes` at `offset` of `total`.
    ApkChunk {
        offset: u64,
        total: u64,
        bytes: Vec<u8>,
    },
    /// Hardware sensors (temperatures, fans, GPU, battery), every ~2 s
    /// while a stats screen is on show. Only what this PC reports.
    Sensors(Sensors),
    /// What this PC can't do: gallery entries (catalog ids) to list as
    /// unsupported.
    Unsupported {
        catalog: Vec<String>,
    },
    /// The next 24 hours and 7 days (with [`ServerMsg::Weather`]).
    Forecast(Forecast),
    /// Shuffle / repeat / liked for the player (None: it can't say).
    MediaExtras {
        shuffle: Option<bool>,
        repeat: Option<u8>,
        liked: Option<bool>,
    },
    /// Lyrics for the playing song (`key` = "title\u{1f}artist"); empty
    /// lines: none found.
    Lyrics {
        key: String,
        synced: bool,
        lines: Vec<LyricLine>,
    },
    /// Audio levels of what the PC plays (16 bands, 0–255), ~30 a second
    /// while a phone watches them.
    Levels {
        bands: Vec<u8>,
    },
    /// Which pages sit under which (child id, parent id), sent with the
    /// layout. Pages not listed are top-level screens.
    PageParents {
        links: Vec<(String, String)>,
    },
    /// AI agents waiting for an answer right now (the whole list: an ask
    /// answered anywhere, or given up on, just drops out of it).
    AgentAsks(Vec<AgentAsk>),
    /// The same asks with what the card shows besides (phones that know it
    /// ignore [`ServerMsg::AgentAsks`]), and how recent ones ended.
    AgentQueue {
        asks: Vec<AgentAskMore>,
        ended: Vec<AgentEnd>,
    },
    /// Deprecated (1.13): never sent. It carried the PC's old offline
    /// switch (1.11–1.12), which is gone. Kept so the variant indices after
    /// it don't move (postcard is positional); phones ignore it.
    Offline {
        on: bool,
    },
    /// Music services the PC can use for the queue and lyrics (on connect
    /// and on change).
    MusicServices(Vec<MusicService>),
    /// The Claude Code profile ("default", "sol"…) of the sessions with a
    /// waiting ask, by session id, from the hook's `transcript_path`. Sent
    /// just before [`ServerMsg::AgentQueue`] (a separate message so phones
    /// that don't know it still read the queue).
    AgentProfiles {
        sessions: std::collections::BTreeMap<String, String>,
    },
    /// Progress of every multi-step ask (sent with [`ServerMsg::AgentQueue`]),
    /// so all phones show the same question, picks and countdown. A
    /// separate message rather than a field of [`AgentAsk`]: older phones
    /// decode that struct and would break on a new field.
    AgentSteps(Vec<AgentStep>),
    /// Where AI questions go (see [`ClientMsg::SetAskRoute`]): the default
    /// and every Claude Code profile the PC knows, each with its own route
    /// or "" (the default). On connect and when it changes.
    AskRoutes {
        route: String,
        profiles: Vec<(String, String)>,
    },
    /// Short notes about asks that went to the terminal, not to a card
    /// ("terminal" mode, or the rest of a question ask the phone timed
    /// out on), recent ones only. Sent after [`ServerMsg::AgentSteps`];
    /// phones show each new `id` once, for a few seconds.
    AgentNotices(Vec<AgentNotice>),
    /// The ids of waiting asks that Claude Code's own box has now ("both"
    /// mode: the phone's glance ran out untouched): phones show those
    /// cards read-only, "answering in the terminal", until they end. The
    /// whole list each time; sent before [`ServerMsg::AgentQueue`], so a
    /// card never shows as answerable first.
    AgentInTerminal(Vec<String>),
    /// Reply to [`ClientMsg::Logs`]: the last lines (oldest first).
    Logs {
        source: String,
        title: String,
        lines: Vec<String>,
    },
    /// Whether anyone is at the PC (see [`PcPresence`]). Sent on connect,
    /// just before [`ServerMsg::Welcome`], and on every change. Phones with
    /// "Sleep with the PC" on turn their screen off while it isn't
    /// [`PcPresence::Active`], and back on when it is.
    Presence {
        state: PcPresence,
    },
    /// Every GPU and power source the PC has (sent with [`ServerMsg::Sensors`]
    /// when it changes), and whether the PC runs in lite mode. `Sensors`
    /// keeps its single `gpu` / `battery` for apps that predate this.
    Hardware(Hardware),
    /// Sent instead of [`ServerMsg::Welcome`] to a device the PC doesn't
    /// trust yet (its path came up with a Noise XX handshake). The phone
    /// shows the code it derived from that handshake ("Type this code on
    /// your PC"); nothing else reaches it until the PC's user types it.
    /// `path`: "usb" or "wifi"; `fingerprint`: the PC key's
    /// (`mira_link::secure::fingerprint`), `expires_in`: seconds.
    PairPending {
        host: String,
        os: String,
        fingerprint: String,
        path: String,
        expires_in: u32,
    },
    /// The end of a pending pairing. `ok`: the PC trusts this device now
    /// (the phone remembers the PC's key and sends its Hello again, which
    /// gets the usual Welcome). Not ok: `reason` says why; the PC closes
    /// the session.
    PairResult {
        ok: bool,
        reason: String,
    },
    /// File sharing, PC side (see [`FileMsg`]).
    File(FileMsg),
    /// The PC's network card addresses ("aa:bb:cc:dd:ee:ff"), sent after
    /// [`ServerMsg::Welcome`]: the phone keeps them to wake the PC with
    /// (Wake-on-LAN). Older phones ignore it.
    Wake {
        macs: Vec<String>,
    },
    /// What this phone may do with AI sessions (after the Hello, and when
    /// it changes).
    AiSteering(AiSteering),
    /// How the [`ClientMsg::AiSteer`] with this id went.
    AiSteered {
        id: String,
        ok: bool,
        text: String,
    },
    /// What this PC takes from the phone (see [`ContinuityCaps`]); sent
    /// once per session, after [`ServerMsg::Welcome`].
    Continuity(ContinuityCaps),
    /// The PC's user dismissed this phone notification (its
    /// [`PhoneNotification::key`]): the phone cancels it if its user
    /// allowed that.
    PhoneNotifDismiss { key: String },
    /// Text copied on the PC (or sent from the desktop): the phone puts it
    /// on its clipboard. Only sent to a live session, never queued.
    Clipboard { text: String },
    /// The PC's user pressed one of this phone notification's buttons
    /// ([`PhoneNotifAction`]): the phone fires it if the notification is
    /// still showing and its button `index` still has this `title`, with
    /// `text` as the typed answer for an `input` one.
    PhoneNotifAction { key: String, index: u8, title: String, text: Option<String> },
    /// "Find my phone": ring out loud, or stop. Only to a phone that said
    /// it can ([`PhoneCaps::ring`]).
    Ring { on: bool },
    /// The notifications still showing on the PC and what the phone can do
    /// with each (the whole list, on connect and on change).
    NotifControls(Vec<NotifControl>),
    /// Whether this PC can write down speech ([`ClientMsg::Dictate`]); if
    /// not, `why` in words for the user.
    Speech { ready: bool, why: String },
    /// What was said (`ok`), or what went wrong.
    Dictated { id: u32, ok: bool, text: String },
}

/// See [`ServerMsg::Hardware`].
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct Hardware {
    pub gpus: Vec<Gpu>,
    /// The PC's own batteries and UPSes (not peripherals).
    pub power: Vec<PowerSource>,
    /// Lite mode is on (low-power PC): the phone may lower its frame rate.
    pub lite: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct Gpu {
    /// Stable id: the DRM card ("card1"), "nvidia:0", or the adapter LUID.
    pub id: String,
    /// "amd", "intel", "nvidia", "arm" or "other".
    pub vendor: String,
    pub discrete: bool,
    /// Runtime-suspended (a hybrid laptop's idle dGPU): nothing was read,
    /// so it stays asleep.
    pub asleep: bool,
    pub info: GpuInfo,
    pub fan_rpm: Option<f32>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct PowerSource {
    pub id: String,
    pub name: String,
    /// "battery" or "ups".
    pub kind: String,
    pub pct: f32,
    pub charging: bool,
    /// On mains / external power (a full battery, a UPS that isn't
    /// discharging).
    pub plugged: bool,
    pub power_w: Option<f32>,
    /// Minutes to empty (discharging) or to full (charging), when known.
    pub minutes: Option<u32>,
}

/// What the PC is up to, for phones that sleep with it. Postcard numbers
/// variants by position: only ever add new ones at the end.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PcPresence {
    /// Someone is using it (or nothing says otherwise).
    #[default]
    Active,
    /// The session is locked.
    Locked,
    /// Every display is off (DPMS); the PC still runs.
    DisplayOff,
    /// About to suspend (sent before it does; the link drops next).
    Sleeping,
    /// No keyboard or mouse input for the configured minutes.
    Idle,
}

/// An ask the terminal takes, as the phone mentions it in passing.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AgentNotice {
    pub id: String,
    /// "Claude is asking in the terminal", "Asked in the terminal".
    pub text: String,
    /// The Claude Code profile ("sol"), if known.
    pub profile: String,
    pub project: String,
    /// What is asked: the ask's title ("Run the tests"…).
    pub title: String,
    /// Unix seconds (PC clock).
    pub at: u64,
}

/// How far the user got in a question ask, and that step's countdown.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AgentStep {
    pub id: String,
    /// The question shown (== the number of questions: the review).
    pub step: u32,
    /// Answers given so far, per question text.
    pub answers: Vec<(String, String)>,
    /// Unix seconds (PC clock) when this step started and when it times
    /// out. Phones count `until - since` from when they learn of the step,
    /// so the two clocks needn't agree.
    pub since: u64,
    pub until: u64,
}

/// A music service as Settings → Widgets → Music services shows it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct MusicService {
    /// "cider" | "spotify" | "ytmusic" | "mpd"
    pub id: String,
    pub name: String,
    /// "connected" | "found" (running, not connected yet) | "setup"
    /// (running, needs a step in the app first: see `guide`) | "absent"
    /// (not running / not set up). ("offline" was sent by 1.11–1.12 while
    /// the PC's offline switch was on; never now.)
    pub state: String,
    /// One short line, e.g. "Token read from Cider's settings".
    pub detail: String,
    /// A Connect button makes sense ([`ClientMsg::MusicConnect`]).
    pub can_connect: bool,
    /// Steps to show when Connect can't work yet (one per line).
    pub guide: String,
}

/// An AI coding agent (Claude Code…) asks something and waits.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AgentAsk {
    pub id: String,
    /// "claude"
    pub agent: String,
    pub session: String,
    /// Project folder name.
    pub project: String,
    /// "permission" | "question" | "plan"
    pub kind: String,
    pub tool: String,
    /// One line: "Run a command", "Edit main.rs"…
    pub title: String,
    /// The command, diff, plan or other input, readable and trimmed.
    pub preview: String,
    /// For "question".
    pub questions: Vec<AgentQuestion>,
    /// "Always allow" makes sense (the agent offered a rule).
    pub can_always: bool,
    /// Unix seconds.
    pub since: u64,
    /// Unix seconds when the PC stops waiting (then the terminal asks).
    pub until: u64,
}

/// An [`AgentAsk`] with the details its card shows.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AgentAskMore {
    pub ask: AgentAsk,
    /// The session's title ("feedback sliders"), if Claude Code named it.
    pub session_title: String,
    /// Working directory, `~` for home.
    pub cwd: String,
    /// "Always allow" choices, narrowest first.
    pub scopes: Vec<AgentScope>,
    /// "danger" | "safe" (read-only) | "" (can't tell).
    pub risk: String,
    /// The risk chip: "Deletes files", "Read-only"…
    pub risk_label: String,
    /// What a destructive command does, in plain words.
    pub why: String,
    /// The edited file (Edit / Write).
    pub file: String,
    /// Lines added / removed (Edit / Write).
    pub adds: u32,
    pub dels: u32,
}

/// One way to "always allow": one of the agent's permission suggestions.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AgentScope {
    /// Its place in the agent's own list (what the answer names).
    pub index: u32,
    /// "This exact command", "cargo build:*", "Allow all edits"…
    pub label: String,
    /// "Any cargo build in this project"…
    pub detail: String,
}

/// How an ask stopped waiting.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AgentEnd {
    pub id: String,
    /// "answered" (a phone), "terminal" (answered there), "timeout",
    /// "handoff" (a phone sent it to the terminal), "gone" (the agent
    /// stopped asking).
    pub how: String,
    /// "Allowed", "Denied", "Answered"… (empty when nothing was decided).
    pub result: String,
    /// Unix seconds.
    pub at: u64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AgentQuestion {
    pub question: String,
    pub header: String,
    pub options: Vec<AgentOption>,
    pub multi: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AgentOption {
    pub label: String,
    pub description: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct LyricLine {
    /// Start, ms into the song (0 for unsynced lyrics).
    pub ms: u64,
    pub text: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct Forecast {
    pub hourly: Vec<HourForecast>,
    pub daily: Vec<DayForecast>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct HourForecast {
    pub hour: u8,
    pub temp: f32,
    pub code: u8,
    /// Chance of rain, %.
    pub rain_pct: u8,
    pub is_day: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct DayForecast {
    /// "Mon", "Tue"… (local).
    pub day: String,
    pub high: f32,
    pub low: f32,
    pub code: u8,
    pub rain_pct: u8,
    pub sunrise: String,
    pub sunset: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct Sensors {
    /// Temperatures in °C. `group`: cpu, core, gpu, disk, board, other.
    pub temps: Vec<Reading>,
    /// Fan speeds in RPM.
    pub fans: Vec<Reading>,
    pub gpu: Option<GpuInfo>,
    pub battery: Option<Battery>,
    /// Average CPU clock (MHz).
    pub cpu_mhz: Option<f32>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct Reading {
    pub id: String,
    pub label: String,
    pub group: String,
    pub value: f32,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct GpuInfo {
    pub name: String,
    pub load_pct: Option<f32>,
    pub temp_c: Option<f32>,
    pub vram_used: Option<u64>,
    pub vram_total: Option<u64>,
    pub power_w: Option<f32>,
    pub mhz: Option<f32>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct Battery {
    pub pct: f32,
    pub charging: bool,
    /// Draw (discharging) or charge rate, watts.
    pub power_w: Option<f32>,
}

/// A list shown by `TileKind::Feed` tiles.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct Feed {
    pub title: String,
    /// Shown in the header, e.g. "3 open" or an error.
    pub status: String,
    pub items: Vec<FeedItem>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct FeedItem {
    pub title: String,
    pub sub: String,
    /// Right-hand text (time, count…).
    pub trailing: String,
    /// "red" | "orange" | "green" | "blue" | "" (dot colour).
    pub accent: String,
    /// What a tap does (interpreted by the daemon), e.g. "open:https://…".
    pub tap: Option<String>,
    /// Picture (cover art) URL, if any.
    pub image: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct WeatherInfo {
    pub place: String,
    /// "°C" or "°F".
    pub unit: String,
    pub temp: f32,
    pub feels: f32,
    /// WMO weather code.
    pub code: u8,
    pub is_day: bool,
    pub humidity: u8,
    pub wind_kmh: f32,
    pub high: f32,
    pub low: f32,
    /// Next hours: (local hour 0-23, temp, WMO code).
    pub hourly: Vec<(u8, f32, u8)>,
    /// Today's sunrise and sunset, local "HH:MM" (empty if unknown).
    #[serde(default)]
    pub sunrise: String,
    #[serde(default)]
    pub sunset: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AiOverview {
    pub sessions: Vec<AiSession>,
    pub tokens_today: u64,
    pub tokens_5h: u64,
    pub usage: AiUsage,
}

/// Usage from local logs (API-equivalent cost estimates) plus, if turned
/// on, the subscription limits Anthropic reports.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AiUsage {
    pub cost_today: f64,
    pub cost_week: f64,
    pub tokens_week: u64,
    /// Today, per model.
    pub models: Vec<AiModelUse>,
    /// Last 7 days, oldest first.
    pub days: Vec<AiDay>,
    /// Per Claude Code profile (~/.claude, ~/.claude-…): today + current block.
    pub profiles: Vec<AiProfileUse>,
    /// Live limits (when enabled).
    pub quota: Vec<AiQuota>,
    /// Where this week's usage went (Claude Code, Chats…), per login.
    pub shares: Vec<AiShare>,
    /// Why there are no live limits ("off", an error…); empty when shown.
    pub quota_note: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AiModelUse {
    pub model: String,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub cost: f64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AiDay {
    /// "Mon", "Tue"…
    pub day: String,
    pub tokens: u64,
    pub cost: f64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AiProfileUse {
    pub profile: String,
    pub tokens_today: u64,
    pub cost_today: f64,
    /// Current 5-hour window estimated from activity: (start, resets) unix s.
    pub block: Option<(u64, u64)>,
    pub block_tokens: u64,
    pub block_cost: f64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AiShare {
    pub profile: String,
    pub name: String,
    /// Share of the weekly limit this used.
    pub percent_of_limit: f32,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AiQuota {
    pub profile: String,
    /// "5-hour", "Week", "Week · Opus"…
    pub label: String,
    pub used_pct: f32,
    /// Unix seconds (0 = unknown).
    pub resets_at: u64,
}

/// Everything about one session (on request).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AiSessionDetail {
    pub id: String,
    pub cwd: String,
    pub permission_mode: String,
    pub started: u64,
    pub tokens_total: u64,
    pub cost_total: f64,
    pub prompts: Vec<String>,
    pub recent: Vec<AiEvent>,
    pub files: Vec<String>,
    pub todos: Vec<AiTodo>,
    pub agents: Vec<AiAgent>,
    pub worktrees: Vec<AiWorktree>,
    pub background: Vec<AiTask>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AiEvent {
    pub at: u64,
    pub tool: String,
    pub summary: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AiTodo {
    pub text: String,
    /// "pending" | "in_progress" | "completed"
    pub status: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AiAgent {
    pub id: String,
    pub kind: String,
    pub description: String,
    pub model: String,
    pub running: bool,
    pub background: bool,
    pub worktree: String,
    pub branch: String,
    pub last_activity: u64,
    /// What it's doing now ("Bash: cargo test"), if running.
    pub current: String,
    pub tokens: u64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AiWorktree {
    pub path: String,
    pub branch: String,
    pub head: String,
    pub is_main: bool,
    /// Agent working in it, if any.
    pub agent: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AiTask {
    pub description: String,
    pub started: u64,
    pub done: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct AiSession {
    /// "claude"
    pub tool: String,
    pub id: String,
    pub title: String,
    pub project: String,
    pub branch: String,
    pub model: String,
    /// "working" | "waiting" | "your-turn" | "idle"
    pub status: String,
    /// What it's waiting for (permission prompt text), if known.
    pub detail: String,
    /// Unix seconds.
    pub last_activity: u64,
    pub last_prompt: String,
    pub tokens_today: u64,
    pub cost_today: f64,
    /// Sub-agents running right now.
    pub agents_running: u8,
    /// Claude Code profile ("claude", "claude-sol"…).
    pub profile: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct PcNotification {
    pub app: String,
    pub title: String,
    pub body: String,
    /// Unix seconds.
    pub time: u64,
}

/// The focused window on the PC.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct FocusInfo {
    /// Window class / executable name, lowercase (e.g. "firefox", "code").
    pub app: String,
    pub title: String,
}

/// A ready-made control for the "add control" gallery.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct CatalogEntry {
    pub id: String,
    pub name: String,
    pub category: String,
    pub icon: Option<String>,
    pub kind: TileKind,
    pub w: u8,
    pub h: u8,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Layout {
    /// Which layout this is ("phone", "tablet").
    pub form: String,
    pub cols: u8,
    pub rows: u8,
    pub pages: Vec<Page>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Page {
    pub id: String,
    pub name: String,
    /// Auto-show when one of these apps is focused on the PC.
    pub apps: Vec<String>,
    pub tiles: Vec<Tile>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Tile {
    pub id: String,
    pub x: u8,
    pub y: u8,
    pub w: u8,
    pub h: u8,
    pub label: String,
    pub icon: Option<String>,
    pub kind: TileKind,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum TileKind {
    Button,
    Toggle,
    Slider,
    NowPlaying,
    Mixer,
    /// Opens the touchpad & keyboard screen on the phone.
    Touchpad,
    /// Shows a bound value (webhook text, number, card).
    Display,
    /// Current weather + next hours (Open-Meteo).
    Weather,
    /// A checklist stored on the PC.
    Notes {
        note: String,
    },
    /// Recent PC notifications.
    Notifications,
    /// Gallery of AI coding sessions (Claude Code).
    AiSessions,
    /// AI usage, cost estimates and subscription limits.
    AiUsage,
    /// One scrolling page with everything: music, alerts, notifications…
    Glance,
    /// Phone-local time tools.
    Timer,
    Pomodoro,
    Stopwatch,
    /// Phone-side media toggles: stream the phone's mic / camera to the PC,
    /// or play the PC's audio on the phone.
    PhoneMic,
    PhoneCamera,
    PcAudioHere,
    /// A widget provided by a WASM plugin; state arrives as `TileState::Card`.
    Plugin {
        plugin: String,
        widget: String,
    },
    Stat {
        metric: String,
    },
    Clock,
    /// A list from a feed: "calendar", "github", "queue", "twitch", …
    Feed {
        feed: String,
    },
    /// A weather widget: "sky" (animated), "sun" (sunrise/sunset arc),
    /// "hourly" (temperature graph), "week" (7-day forecast).
    WeatherView {
        view: String,
    },
    /// A music widget: "visualizer", "vinyl", "lyrics", "upnext".
    MusicView {
        view: String,
    },
    /// A group of round quick toggles (mic, speaker, display, do not
    /// disturb…), picked and driven on the phone.
    Controls,
    /// Smart Stack: one slot holding several widgets; swipe between them,
    /// and the phone turns to the one that matters (music playing, a
    /// meeting on, an AI question waiting, CI failing). Members are widget
    /// kinds (not buttons), shown at this tile's size.
    Stack {
        items: Vec<TileKind>,
    },
    /// An app's panel: several buttons and toggles in one tile (OBS scenes
    /// and record/stream, Home Assistant switches, a plugin's actions).
    /// Each part is pressed and lit by its own id, `<panel id>/<n>`; the
    /// phone lays the parts out in order to fill the tile. Only Button
    /// and Toggle parts.
    Panel {
        parts: Vec<Tile>,
    },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum TileState {
    On(bool),
    Value(f32),
    Text(String),
    /// Title, big value, subtitle (plugin widgets).
    Card {
        title: String,
        value: String,
        sub: String,
    },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct NowPlaying {
    /// Player identity, e.g. "spotify", "firefox", "cider".
    pub player: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub playing: bool,
    pub position_ms: Option<u64>,
    pub length_ms: Option<u64>,
    pub can_seek: bool,
    /// Cover art id. The image itself arrives once as [`ServerMsg::Art`];
    /// the phone caches it by this key.
    pub art_key: Option<String>,
}

/// An open media player (for the phone's player switcher).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct PlayerInfo {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AudioState {
    pub outputs: Vec<AudioStream>,
    pub inputs: Vec<AudioStream>,
    /// Per-application playback streams.
    pub apps: Vec<AudioStream>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct AudioStream {
    /// Stable target id: `out:<name>`, `in:<name>`, `app:<name>`.
    pub id: String,
    pub label: String,
    pub volume: f32,
    pub mute: bool,
    pub is_default: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct SysStats {
    pub cpu_pct: f32,
    pub per_core_pct: Vec<f32>,
    pub mem_used: u64,
    pub mem_total: u64,
    pub swap_used: u64,
    pub swap_total: u64,
    pub cpu_temp_c: Option<f32>,
    pub net_rx_bps: u64,
    pub net_tx_bps: u64,
    pub disks: Vec<DiskStat>,
    pub uptime_s: u64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct DiskStat {
    pub mount: String,
    pub used: u64,
    pub total: u64,
}

pub fn encode<T: Serialize>(msg: &T) -> Vec<u8> {
    postcard::to_stdvec(msg).expect("message serialization is infallible")
}

pub fn decode<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> Result<T, postcard::Error> {
    postcard::from_bytes(bytes)
}

#[cfg(test)]
mod wire_order {
    //! Postcard numbers variants by position: an app and a PC a version
    //! apart only understand each other if no variant ever moves. New ones
    //! go at the end, and get added at the end of these lists.
    use super::*;

    /// The variant at each wire index (decoded from zeroed fields).
    fn names<T: serde::de::DeserializeOwned + Serialize>() -> Vec<String> {
        (0u8..)
            .map_while(|i| {
                let mut b = vec![i];
                b.extend([0u8; 512]);
                let v: T = postcard::from_bytes(&b).ok()?;
                let j = serde_json::to_value(&v).ok()?;
                Some(match j {
                    serde_json::Value::String(s) => s,
                    serde_json::Value::Object(m) => m.keys().next()?.clone(),
                    _ => return None,
                })
            })
            .collect()
    }

    #[test]
    fn client_messages_keep_their_places() {
        assert_eq!(
            names::<ClientMsg>(),
            [
                "Hello", "Echo", "Press", "Release", "Slider", "Media", "SetVolume", "SetMute", "Input", "Edit", "Note",
                "MediaOpen", "MediaClose", "Players", "MediaSelect", "SetDefaultAudio", "PcAudio", "RegisterDevice", "System",
                "AiDetail", "FeedTap", "SetWorldCities", "ApkChunk", "WatchStats", "Vitals", "WatchLevels",
                "WatchQuota", "AgentAnswer", "AgentSeen", "AgentFocus", "SetOffline", "MusicConnect", "WantArt",
                "AgentProgress", "SetAskRoute", "Logs", "PairCancel", "File", "Unpair", "AiSteer", "PhoneNotif",
                "PhoneCan", "RingEnded", "NotifAct", "Dictate",
            ]
        );
    }

    #[test]
    fn server_messages_keep_their_places() {
        assert_eq!(
            names::<ServerMsg>(),
            [
                "Welcome", "Echo", "Toast", "Layout", "TileState", "NowPlaying", "Players", "Audio", "Stats", "Focus", "ShowPage",
                "Catalog", "MediaStatus", "PcAudioFormat", "EditRejected", "Ai", "AiDetail", "Notification", "Notifications",
                "Notes", "Weather", "Feed", "Art", "Dnd", "WorldCities", "AppUpdate", "ApkChunk", "Sensors",
                "Unsupported", "Forecast", "MediaExtras", "Lyrics", "Levels", "PageParents",
                "AgentAsks", "AgentQueue", "Offline", "MusicServices", "AgentProfiles", "AgentSteps",
                "AskRoutes", "AgentNotices", "AgentInTerminal", "Logs", "Presence", "Hardware",
                "PairPending", "PairResult", "File", "Wake", "AiSteering", "AiSteered",
                "Continuity", "PhoneNotifDismiss", "Clipboard", "PhoneNotifAction",
                "Ring", "NotifControls", "Speech", "Dictated",
            ]
        );
    }

    /// A deeply nested edit is refused while decoding (no stack overflow).
    #[test]
    fn nested_edits_are_bounded() {
        let mut e = LayoutEdit::Undo;
        for _ in 0..MAX_EDIT_DEPTH {
            e = LayoutEdit::Batch { edits: vec![e] };
        }
        let ok = encode(&ClientMsg::Edit(e.clone()));
        assert!(decode::<ClientMsg>(&ok).is_ok());
        let deep = encode(&ClientMsg::Edit(LayoutEdit::Join { edits: vec![e] }));
        assert!(decode::<ClientMsg>(&deep).is_err());
        // A hostile message: 100k levels in ~200 KB.
        let mut evil = vec![9u8]; // ClientMsg::Edit
        for _ in 0..100_000 {
            evil.extend([17u8, 1]); // Batch, one edit
        }
        assert!(decode::<ClientMsg>(&evil).is_err());
    }

    #[test]
    fn file_messages_keep_their_places() {
        assert_eq!(
            names::<FileMsg>(),
            ["Ready", "Offer", "Accept", "Decline", "Chunk", "Ack", "Done", "Finished", "Cancel", "Text"]
        );
    }

    /// A chunk's bytes go on the wire as they are (length + bytes).
    #[test]
    fn file_chunks_are_compact() {
        let data = bytes::Bytes::from(vec![7u8; 60_000]);
        let m = ClientMsg::File(FileMsg::Chunk { id: 1, offset: 2, data: data.clone() });
        let b = encode(&m);
        assert!(b.len() < 60_000 + 16, "{}", b.len());
        assert_eq!(decode::<ClientMsg>(&b).unwrap(), m);
    }

    #[test]
    fn phone_notifs_keep_their_places() {
        assert_eq!(names::<PhoneNotif>(), ["Active", "Posted", "Removed"]);
    }

    /// A call from the phone, both ways through postcard, and as the JSON
    /// the app builds (`send_message`) and reads.
    #[test]
    fn phone_notifications_round_trip() {
        let n = PhoneNotification {
            key: "0|com.android.dialer|1|null|10123".into(),
            package: "com.android.dialer".into(),
            app: "Phone".into(),
            title: "Incoming call".into(),
            text: "Alex · Mobile".into(),
            time: 1_765_000_000_000,
            category: "call".into(),
            clearable: false,
            actions: vec![
                PhoneNotifAction { index: 100, title: "Answer".into(), input: false },
                PhoneNotifAction { index: 101, title: "Decline".into(), input: false },
            ],
        };
        for m in [
            ClientMsg::PhoneNotif(PhoneNotif::Posted(n.clone())),
            ClientMsg::PhoneNotif(PhoneNotif::Active(vec![n.clone(), PhoneNotification::default()])),
            ClientMsg::PhoneNotif(PhoneNotif::Removed { key: n.key.clone() }),
        ] {
            assert_eq!(decode::<ClientMsg>(&encode(&m)).unwrap(), m);
        }
        // What Dart sends.
        let j = r#"{"PhoneNotif":{"Posted":{"key":"k","package":"p","app":"A","title":"t","text":"x","time":5,"category":"msg","clearable":true}}}"#;
        let m: ClientMsg = serde_json::from_str(j).unwrap();
        assert!(matches!(&m, ClientMsg::PhoneNotif(PhoneNotif::Posted(p)) if p.category == "msg" && p.clearable));
        let j = r#"{"PhoneNotif":{"Removed":{"key":"k"}}}"#;
        assert_eq!(serde_json::from_str::<ClientMsg>(j).unwrap(), ClientMsg::PhoneNotif(PhoneNotif::Removed { key: "k".into() }));
        // What Dart reads.
        let caps = ServerMsg::Continuity(ContinuityCaps { notifications: true, dismiss: true, clipboard: true });
        assert_eq!(serde_json::to_string(&caps).unwrap(), r#"{"Continuity":{"notifications":true,"dismiss":true,"clipboard":true}}"#);
        assert_eq!(decode::<ServerMsg>(&encode(&caps)).unwrap(), caps);
        let d = ServerMsg::PhoneNotifDismiss { key: "0|a|1|null|2".into() };
        assert_eq!(serde_json::to_string(&d).unwrap(), r#"{"PhoneNotifDismiss":{"key":"0|a|1|null|2"}}"#);
        let c = ServerMsg::Clipboard { text: "héllo".into() };
        assert_eq!(serde_json::to_string(&c).unwrap(), r#"{"Clipboard":{"text":"héllo"}}"#);
        assert_eq!(decode::<ServerMsg>(&encode(&c)).unwrap(), c);
    }

    /// Buttons: from the phone with the notification (an app a version
    /// older sends none in its JSON), and pressed from the PC.
    #[test]
    fn phone_notification_actions_round_trip() {
        let reply = PhoneNotifAction { index: 1, title: "Reply".into(), input: true };
        let n = PhoneNotification { key: "k".into(), category: "msg".into(), actions: vec![reply.clone()], ..Default::default() };
        let m = ClientMsg::PhoneNotif(PhoneNotif::Active(vec![n.clone()]));
        assert_eq!(decode::<ClientMsg>(&encode(&m)).unwrap(), m);
        // What Dart sends.
        let j = r#"{"PhoneNotif":{"Posted":{"key":"k","package":"p","app":"A","title":"t","text":"x","time":5,"category":"msg","clearable":true,"actions":[{"index":1,"title":"Reply","input":true},{"index":0,"title":"Mark as read"}]}}}"#;
        let ClientMsg::PhoneNotif(PhoneNotif::Posted(p)) = serde_json::from_str::<ClientMsg>(j).unwrap() else { panic!() };
        assert_eq!(p.actions, [reply, PhoneNotifAction { index: 0, title: "Mark as read".into(), input: false }]);
        // No `actions` in the JSON: none.
        let j = r#"{"PhoneNotif":{"Posted":{"key":"k","package":"p","app":"A","title":"t","text":"x","time":5,"category":"msg","clearable":true}}}"#;
        let ClientMsg::PhoneNotif(PhoneNotif::Posted(p)) = serde_json::from_str::<ClientMsg>(j).unwrap() else { panic!() };
        assert!(p.actions.is_empty());
        // What Dart reads.
        let a = ServerMsg::PhoneNotifAction { key: "0|a|1|null|2".into(), index: 1, title: "Reply".into(), text: Some("on my way".into()) };
        assert_eq!(
            serde_json::to_string(&a).unwrap(),
            r#"{"PhoneNotifAction":{"key":"0|a|1|null|2","index":1,"title":"Reply","text":"on my way"}}"#
        );
        assert_eq!(decode::<ServerMsg>(&encode(&a)).unwrap(), a);
        let b = ServerMsg::PhoneNotifAction { key: "k".into(), index: 100, title: "Answer".into(), text: None };
        assert_eq!(serde_json::to_string(&b).unwrap(), r#"{"PhoneNotifAction":{"key":"k","index":100,"title":"Answer","text":null}}"#);
        assert_eq!(decode::<ServerMsg>(&encode(&b)).unwrap(), b);
    }

    #[test]
    fn presence_states_keep_their_places() {
        assert_eq!(names::<PcPresence>(), ["Active", "Locked", "DisplayOff", "Sleeping", "Idle"]);
    }

    #[test]
    fn hardware_reaches_the_phone_as_json() {
        let m = ServerMsg::Hardware(Hardware {
            gpus: vec![Gpu { id: "card0".into(), vendor: "amd".into(), discrete: true, asleep: true, ..Default::default() }],
            power: vec![],
            lite: true,
        });
        let j = serde_json::to_value(&m).unwrap();
        assert_eq!(j["Hardware"]["lite"], true);
        assert_eq!(j["Hardware"]["gpus"][0]["asleep"], true);
        assert_eq!(j["Hardware"]["gpus"][0]["info"]["name"], "");
        let back: ServerMsg = decode(&encode(&m)).unwrap();
        assert_eq!(back, m);
    }

    #[test]
    fn presence_reaches_the_phone_as_json() {
        let m = ServerMsg::Presence { state: PcPresence::DisplayOff };
        assert_eq!(serde_json::to_string(&m).unwrap(), r#"{"Presence":{"state":"DisplayOff"}}"#);
    }

    #[test]
    fn agent_answers_keep_their_places() {
        assert_eq!(
            names::<AgentAnswer>(),
            [
                "Allow", "Deny", "AlwaysAllow", "Answers", "Approve", "KeepPlanning", "OpenOnPc",
                "DenyWith", "AlwaysAllowAt", "ApproveAcceptEdits", "KeepPlanningWith",
            ]
        );
    }

    #[test]
    fn tile_kinds_keep_their_places() {
        assert_eq!(
            names::<TileKind>(),
            [
                "Button", "Toggle", "Slider", "NowPlaying", "Mixer", "Touchpad", "Display", "Weather", "Notes",
                "Notifications", "AiSessions", "AiUsage", "Glance", "Timer", "Pomodoro", "Stopwatch", "PhoneMic",
                "PhoneCamera", "PcAudioHere", "Plugin", "Stat", "Clock", "Feed", "WeatherView", "MusicView",
                "Controls", "Stack", "Panel",
            ]
        );
    }

    #[test]
    fn layout_edits_keep_their_places() {
        assert_eq!(
            names::<LayoutEdit>(),
            [
                "Place", "Add", "Remove", "AddPage", "RemovePage", "RenamePage", "MovePage", "SetPageApps", "MoveToPage",
                "SetLabel", "UndoRemove", "AddPageBelow", "SetView", "BeginEdit", "Undo", "Redo", "AddAt", "Batch", "Join",
            ]
        );
    }
}
