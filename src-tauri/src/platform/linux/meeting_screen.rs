//! The Linux adapter of `MeetingScreen`. A program cannot list the windows of the desktop, so the person chooses the one
//! of the call in the question of the ScreenCast portal, once for each recording. The desktop then gives its pictures over
//! PipeWire and nothing else: no title and no name of a program. What the window shows is read from its own top
//! (`page`), and a browser that shows another page than a call counts as no window.
//!
//! One thread works for each session. The pictures stay in its memory: the newest one, and the one that the caller asked
//! about. The model of the faces runs in a helper of its own (`face_gate`).

mod page;
mod words;

use super::{
    portal::Refusal,
    remote_desktop::Session as Portal,
    screencast::{Screencast, Seen},
};
use crate::platform::{
    meeting_screen::{Command, Event, Layout, MeetingScreen, Message, Rect, ScreenModels, ScreenSession},
    window_pictures::{self, Pictures},
    Code,
};
use image::{imageops, RgbaImage};
use page::Expected;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{channel, sync_channel, Receiver, RecvTimeoutError, Sender, SyncSender},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

const FAILED: Code = "meetingScreenFailed";
/// Messages that wait for the caller. While they are full, pictures are left out.
const QUEUE: usize = 8;
/// The pictures of the window in a second.
const RATE: u32 = 1;
/// The top of a window that holds the tabs and the address of a browser, in pixels, also on a screen with a scale.
const TOP: u32 = 180;
/// Its first rows: a change of the tab always changes them, and a video does not.
const TABS: u32 = 80;
/// The part of the first rows that changes when the page does.
const CHANGED: f32 = 0.01;
/// The rest of the top is read again this often while it changes.
const TOP_EVERY: Duration = Duration::from_secs(3);

pub fn adapter() -> Arc<dyn MeetingScreen> {
    Arc::new(Desktop::default())
}

/// What the person answered for this recording.
#[derive(Clone, Default)]
enum Choice {
    #[default]
    NotAsked,
    Window(Arc<Portal>),
    Nothing,
}

/// The worker that looks at the chosen window now, to be told when the desktop ends it.
type Looking = Arc<Mutex<Option<Sender<Order>>>>;

#[derive(Default)]
struct Desktop {
    choice: Arc<Mutex<Choice>>,
    looking: Looking,
}

impl MeetingScreen for Desktop {
    fn open(&self, models: Option<ScreenModels>) -> Result<Box<dyn ScreenSession>, Code> {
        let (out, messages) = sync_channel(QUEUE);
        let (orders, inbox) = channel();
        let over = Arc::new(AtomicBool::new(false));
        let worker = Worker {
            choice: self.choice.clone(),
            looking: self.looking.clone(),
            over: over.clone(),
            orders: orders.clone(),
            pictures: Pictures::new(models, out.clone()),
            out,
            watch: None,
        };
        thread::Builder::new().name("meeting-window".into()).spawn(move || worker.run(&inbox)).map_err(|_| FAILED)?;
        Ok(Box::new(Session { orders, messages: Mutex::new(messages), over }))
    }

    fn asks_for_window(&self) -> bool {
        true
    }

    fn forget_window(&self) {
        *self.choice.lock().unwrap() = Choice::NotAsked;
    }
}

enum Order {
    Command(Command),
    /// A new picture is in the slot of the watch.
    Frame,
    /// The window closed, or the person stopped it in the desktop.
    Gone,
    End,
}

struct Session {
    orders: Sender<Order>,
    messages: Mutex<Receiver<Message>>,
    over: Arc<AtomicBool>,
}

impl ScreenSession for Session {
    fn send(&self, command: Command) -> Result<(), Code> {
        self.orders.send(Order::Command(command)).map_err(|_| FAILED)
    }

    fn receive(&self, wait: Duration) -> Option<Message> {
        match self.messages.lock().ok()?.recv_timeout(wait) {
            Ok(message) => Some(message),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => Some(Message::Ended),
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.over.store(true, Ordering::SeqCst);
        let _ = self.orders.send(Order::End);
    }
}

struct Watch {
    expected: Expected,
    pictures: bool,
    /// The newest picture, until the worker takes it.
    slot: Arc<Mutex<Option<RgbaImage>>>,
    /// The top of the window when it was read, when that was, and the call it showed.
    top: Option<(RgbaImage, Instant, Option<Layout>)>,
    /// What the caller was told: a call, or none.
    told: Option<Option<Layout>>,
    /// The room of the page, as it was read first. Another page leaves it: the call goes on behind it.
    room: Option<String>,
    /// The caller does not know the room yet.
    moved: bool,
    _pictures: Screencast,
}

struct Worker {
    choice: Arc<Mutex<Choice>>,
    looking: Looking,
    over: Arc<AtomicBool>,
    orders: Sender<Order>,
    pictures: Pictures,
    out: SyncSender<Message>,
    watch: Option<Watch>,
}

/// The caller is gone, or the session cannot go on.
struct Over;

impl From<std::sync::mpsc::SendError<Message>> for Over {
    fn from(_: std::sync::mpsc::SendError<Message>) -> Self {
        Self
    }
}

impl Worker {
    fn run(mut self, inbox: &Receiver<Order>) {
        while let Ok(order) = inbox.recv() {
            let went = match order {
                Order::Command(command) => self.obey(command),
                Order::Frame => self.frame(),
                Order::Gone => self.gone(),
                Order::End => return,
            };
            if went.is_err() {
                return;
            }
        }
    }

    fn say(&self, event: Event) -> Result<(), Over> {
        Ok(self.out.send(Message::Event(event))?)
    }

    fn obey(&mut self, command: Command) -> Result<(), Over> {
        match command {
            Command::Watch { apps, browsers, pictures } => self.start(expected(&apps, &browsers), pictures),
            Command::Read => self.read(),
            Command::Analyze { frame } => self.pictures.analyze(frame).then_some(()).ok_or(Over),
            Command::Screen { frame, rect } => self.pictures.screen(frame, rect).then_some(()).ok_or(Over),
            Command::Keep { frame, rect } => self.pictures.keep(frame, rect).then_some(()).ok_or(Over),
            Command::Stop => {
                self.stop();
                Ok(())
            }
        }
    }

    fn stop(&mut self) {
        self.watch = None;
        self.pictures.forget();
    }

    fn start(&mut self, expected: Expected, pictures: bool) -> Result<(), Over> {
        self.stop();
        *self.looking.lock().unwrap() = Some(self.orders.clone());
        let Some(window) = self.window()? else { return self.say(Event::Denied) };
        let slot: Arc<Mutex<Option<RgbaImage>>> = Arc::default();
        let (filled, orders) = (slot.clone(), self.orders.clone());
        let node = window.shown.ok_or(Over)?.node;
        let take = move |seen: Seen| match seen {
            Seen::Picture { width, height, stride, pixels } => {
                let Some(image) = window_pictures::rgba(width, height, stride, pixels) else { return };
                if filled.lock().unwrap().replace(image).is_none() {
                    let _ = orders.send(Order::Frame);
                }
            }
            Seen::Ended => drop(orders.send(Order::Gone)),
            Seen::Pointer(_) => {}
        };
        let started = window.pictures().ok().and_then(|remote| Screencast::start(remote, node, RATE, None, take).ok());
        let Some(running) = started else {
            self.say(Event::Failed(FAILED))?;
            return Err(Over);
        };
        self.watch = Some(Watch { expected, pictures, slot, top: None, told: None, room: None, moved: false, _pictures: running });
        Ok(())
    }

    /// The window that the person chose for this recording, and none when they chose none. It asks when nobody did.
    fn window(&self) -> Result<Option<Arc<Portal>>, Over> {
        match self.choice.lock().unwrap().clone() {
            Choice::Window(window) => return Ok(Some(window)),
            Choice::Nothing => return Ok(None),
            Choice::NotAsked => {}
        }
        let chosen = Portal::choose_window(&|| self.over.load(Ordering::SeqCst));
        if self.over.load(Ordering::SeqCst) {
            return Err(Over);
        }
        let (choice, looking) = (self.choice.clone(), self.looking.clone());
        // The desktop may end it between two watches, as when the recording is paused.
        let ended = move || {
            let choice = std::mem::replace(&mut *choice.lock().unwrap(), Choice::Nothing);
            if let Some(looking) = &*looking.lock().unwrap() {
                let _ = looking.send(Order::Gone);
            }
            // Its end calls the desktop, which is not for this thread.
            thread::spawn(move || drop(choice));
        };
        let heard = chosen.and_then(|mut window| window.on_end(ended).map(|()| window));
        let (kept, answer) = match heard.map(Arc::new) {
            Ok(window) => (Choice::Window(window.clone()), Ok(Some(window))),
            Err(Refusal::Portal) => {
                self.say(Event::Failed(FAILED))?;
                return Err(Over);
            }
            Err(Refusal::Person | Refusal::LookOnly) => (Choice::Nothing, Ok(None)),
        };
        *self.choice.lock().unwrap() = kept;
        answer
    }

    fn gone(&mut self) -> Result<(), Over> {
        if self.watch.is_none() {
            return Ok(());
        }
        self.stop();
        *self.choice.lock().unwrap() = Choice::Nothing;
        self.say(Event::Denied)
    }

    fn frame(&mut self) -> Result<(), Over> {
        let Some(watch) = &mut self.watch else { return Ok(()) };
        let Some(image) = watch.slot.lock().unwrap().take() else { return Ok(()) };
        let layout = watch.call(&image);
        if watch.told != Some(layout) {
            watch.told = Some(layout);
            self.out.send(Message::Event(layout.map_or(Event::NoWindow, Event::Window)))?;
        }
        if layout.is_none() {
            self.pictures.forget();
            return Ok(());
        }
        if std::mem::take(&mut watch.moved) {
            // One window is all that is seen here, and its end is `Denied`: it never says that a call is open.
            self.out.send(Message::Event(Event::Call { open: false, title: None, windows: watch.room.iter().cloned().collect() }))?;
        }
        self.pictures.add(image, watch.pictures);
        Ok(())
    }

    /// The name on the tile that the program marks. Nothing of the picture is kept for it.
    fn read(&self) -> Result<(), Over> {
        let Some((layout, window)) = self.watch.as_ref().and_then(|watch| watch.told.flatten()).zip(self.pictures.newest()) else { return Ok(()) };
        let look = window_pictures::speaker(window, layout, |window, label| words::read(window, label, words::Drawn::White));
        Ok(self.out.send(Message::Look(look))?)
    }
}

impl Watch {
    /// The call that a picture of the window shows. The top is read again when it changed.
    fn call(&mut self, window: &RgbaImage) -> Option<Layout> {
        if let Expected::Any(layout) = self.expected {
            return Some(layout);
        }
        let top = imageops::crop_imm(window, 0, 0, window.width(), TOP.min(window.height())).to_image();
        if let Some((read, at, layout)) = &self.top {
            let same = top.dimensions() == read.dimensions() && (top == *read || (!tabs_changed(read, &top) && at.elapsed() < TOP_EVERY));
            if same {
                return *layout;
            }
        }
        let lines: Vec<String> = words::read(&top, Rect::new(0.0, 0.0, 1.0, 1.0), words::Drawn::Bars).unwrap_or_default().into_iter().map(|line| line.text).collect();
        let shown = page::call(self.expected, &lines);
        let layout = shown.as_ref().map(|shown| shown.layout);
        if let Some(room) = shown.and_then(|shown| shown.room) {
            if !self.room.as_ref().is_some_and(|known| page::same_room(known, &room)) {
                (self.room, self.moved) = (Some(room), true);
            }
        }
        self.top = Some((top, Instant::now(), layout));
        layout
    }
}

fn expected(apps: &[String], browsers: &[String]) -> Expected {
    let has = |id: &str| apps.iter().any(|app| app == id);
    if !browsers.is_empty() {
        Expected::Page
    } else if has("teams-for-linux") {
        Expected::Teams
    } else {
        Expected::Any(if has("us.zoom.Zoom") { Layout::Zoom } else { Layout::Other })
    }
}

fn tabs_changed(before: &RgbaImage, now: &RgbaImage) -> bool {
    let length = (now.width() * TABS.min(now.height()) * 4) as usize;
    let changed = before.as_raw()[..length].chunks_exact(4).zip(now.as_raw()[..length].chunks_exact(4)).filter(|(a, b)| a != b).count();
    changed as f32 > (length / 4) as f32 * CHANGED
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn window(width: u32, height: u32) -> RgbaImage {
        RgbaImage::from_pixel(width, height, Rgba([10, 20, 30, 255]))
    }

    #[test]
    fn a_tab_that_changes_is_seen_and_a_small_mark_is_not() {
        let before = window(1000, TOP);
        let mut now = before.clone();
        for x in 0..20 {
            now.put_pixel(x, 5, Rgba([255, 0, 0, 255]));
        }
        assert!(!tabs_changed(&before, &now), "a mark on a tab");
        (0..200).for_each(|x| (0..40).for_each(|y| now.put_pixel(x, y, Rgba([255; 4]))));
        assert!(tabs_changed(&before, &now));
    }

    #[test]
    fn what_the_window_must_show_follows_the_program_of_the_recording() {
        let ids = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
        assert_eq!(expected(&ids(&["firefox"]), &ids(&["firefox"])), Expected::Page);
        assert_eq!(expected(&ids(&["teams-for-linux"]), &[]), Expected::Teams);
        assert_eq!(expected(&ids(&["zoom", "us.zoom.Zoom"]), &[]), Expected::Any(Layout::Zoom));
    }
}
