//! What Calendar has, kept up to date for the clock and its panel: the events and the
//! calendars they are in, read again when either file changes, and changed here (an event
//! done or taken away) by reading what is kept at that moment and writing it back.

use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError},
    time::{Duration, Instant, SystemTime},
};

use calendar_data::{
    calendars::{self, CalendarInfo},
    event::{self, Event},
};

/// How often the files are looked at for a change.
const CHECK_EVERY: Duration = Duration::from_secs(1);
/// How long to wait before restarting the agenda worker if it exited unexpectedly.
const WORKER_RETRY: Duration = Duration::from_secs(5);
const CALENDARS_FILE: &str = "calendars.tsv";

type Stamp = (Option<SystemTime>, Option<SystemTime>);
type EventChange = Box<dyn FnOnce(&mut Vec<Event>) + Send>;

struct Snapshot {
    events: Vec<Event>,
    calendars: Vec<CalendarInfo>,
}

enum WorkerState {
    Idle,
    Running {
        commands: Sender<EventChange>,
        updates: Receiver<Snapshot>,
    },
    RetryAfter(Instant),
}

pub struct Agenda {
    events: Vec<Event>,
    calendars: Vec<CalendarInfo>,
    worker: WorkerState,
    /// Counts each change, so what shows it is drawn again.
    pub revision: u64,
}

fn modified(path: Option<PathBuf>) -> Option<SystemTime> {
    std::fs::metadata(path?).and_then(|meta| meta.modified()).ok()
}

fn stamp() -> Stamp {
    (
        modified(event::events_file()),
        modified(event::data_dir().map(|dir| dir.join(CALENDARS_FILE))),
    )
}

impl Default for Agenda {
    fn default() -> Self {
        Self {
            events: Vec::new(),
            calendars: calendars::defaults(),
            worker: WorkerState::Idle,
            revision: 0,
        }
    }
}

fn run_agenda_worker<E>(
    commands: &Receiver<EventChange>,
    updates: &Sender<Snapshot>,
    check_every: Duration,
    mut read_stamp: impl FnMut() -> Stamp,
    mut load_events: impl FnMut() -> Result<Vec<Event>, E>,
    mut save_events: impl FnMut(&[Event]) -> Result<(), E>,
    mut load_calendars: impl FnMut() -> Vec<CalendarInfo>,
    mut on_update: impl FnMut(),
) where
    E: std::fmt::Display,
{
    let mut last_stamp = read_stamp();
    let mut last_events = match load_events() {
        Ok(events) => events,
        Err(err) => {
            tracing::warn!("calendar: {err}");
            Vec::new()
        }
    };
    if updates
        .send(Snapshot { events: last_events.clone(), calendars: load_calendars() })
        .is_err()
    {
        return;
    }
    on_update();

    loop {
        match commands.recv_timeout(check_every) {
            Ok(first) => {
                // What cannot be read is not written over.
                let mut events = match load_events() {
                    Ok(events) => events,
                    Err(err) => {
                        tracing::warn!("calendar: {err}");
                        continue;
                    }
                };
                first(&mut events);
                while let Ok(more) = commands.try_recv() {
                    more(&mut events);
                }
                if let Err(err) = save_events(&events) {
                    tracing::warn!("calendar: {err}");
                    continue;
                }
                last_events = events;
                last_stamp = read_stamp();
                let calendars = load_calendars();
                if updates.send(Snapshot { events: last_events.clone(), calendars }).is_err() {
                    break;
                }
                on_update();
            }
            Err(RecvTimeoutError::Timeout) => {
                let found = read_stamp();
                if found == last_stamp {
                    continue;
                }
                last_stamp = found;
                // Unreadable, the events shown stay as they were.
                match load_events() {
                    Ok(events) => last_events = events,
                    Err(err) => tracing::warn!("calendar: {err}"),
                }
                let calendars = load_calendars();
                if updates.send(Snapshot { events: last_events.clone(), calendars }).is_err() {
                    break;
                }
                on_update();
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn spawn_agenda_worker() -> Option<(Sender<EventChange>, Receiver<Snapshot>)> {
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let (upd_tx, upd_rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("nekoland-agenda".into())
        .spawn(move || {
            run_agenda_worker(
                &cmd_rx,
                &upd_tx,
                CHECK_EVERY,
                stamp,
                event::load,
                event::save,
                calendars::load,
                crate::text::redraw_soon,
            );
        })
        .inspect_err(|err| tracing::warn!("agenda: {err}"))
        .ok()?;
    Some((cmd_tx, upd_rx))
}

impl Agenda {
    fn ensure_worker(&mut self, now: Instant, force: bool) {
        let should_spawn = match &self.worker {
            WorkerState::Idle => true,
            WorkerState::Running { .. } => false,
            WorkerState::RetryAfter(at) => force || now >= *at,
        };
        if !should_spawn {
            return;
        }
        self.worker = match spawn_agenda_worker() {
            Some((commands, updates)) => WorkerState::Running { commands, updates },
            None => WorkerState::RetryAfter(now + WORKER_RETRY),
        };
    }

    pub fn events(&self) -> &[Event] {
        &self.events
    }

    pub fn calendars(&self) -> &[CalendarInfo] {
        &self.calendars
    }

    /// Whether events of calendar `index` are shown.
    pub fn shown(&self, index: usize) -> bool {
        self.calendars.get(index).is_none_or(|info| info.shown)
    }

    /// Collects updates read in the background since the last frame. Returns whether anything did.
    pub fn refresh(&mut self) -> bool {
        let now = Instant::now();
        self.ensure_worker(now, false);
        let mut changed = false;
        let mut disconnected = false;
        if let WorkerState::Running { updates, .. } = &self.worker {
            loop {
                match updates.try_recv() {
                    Ok(snapshot) => {
                        self.events = snapshot.events;
                        self.calendars = snapshot.calendars;
                        self.revision += 1;
                        changed = true;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if disconnected {
            self.worker = WorkerState::RetryAfter(now + WORKER_RETRY);
        }
        changed
    }

    /// Changes the events as they are kept now, and keeps them on the agenda worker thread.
    pub fn change(&mut self, change: impl FnOnce(&mut Vec<Event>) + Send + 'static) {
        let now = Instant::now();
        self.ensure_worker(now, true);
        let failed = match &self.worker {
            WorkerState::Running { commands, .. } => commands.send(Box::new(change)).is_err(),
            WorkerState::Idle | WorkerState::RetryAfter(_) => false,
        };
        if failed {
            self.worker = WorkerState::RetryAfter(now + WORKER_RETRY);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{run_agenda_worker, Agenda, EventChange, Snapshot};
    use calendar_data::{
        calendars,
        event::{Event, Kind, Repeat},
    };
    use std::{
        sync::{
            atomic::{AtomicUsize, Ordering},
            mpsc, Arc, Mutex,
        },
        time::{Duration, SystemTime, UNIX_EPOCH},
    };

    fn sample_event(id: &str, title: &str) -> Event {
        Event {
            id: id.into(),
            kind: Kind::Reminder,
            date: calendar_data::Date::new(2026, 6, 1).unwrap(),
            start: None,
            end: None,
            calendar: 0,
            title: title.into(),
            location: String::new(),
            url: String::new(),
            notes: String::new(),
            alert: None,
            repeat: Repeat::Never,
            until: None,
            done: false,
            skipped: Vec::new(),
        }
    }

    #[test]
    fn default_agenda_uses_default_calendars_and_respects_visibility() {
        let agenda = Agenda::default();
        assert!(agenda.events().is_empty());
        assert_eq!(agenda.calendars().len(), calendars::defaults().len());
        assert!(agenda.shown(0));
    }

    #[test]
    fn worker_loads_initial_events_applies_mutations_and_picks_up_disk_changes() {
        let disk = Arc::new(Mutex::new((
            vec![sample_event("1", "First")],
            (Some(UNIX_EPOCH), None),
        )));
        let wakeups = Arc::new(AtomicUsize::new(0));
        let (cmd_tx, cmd_rx) = mpsc::channel::<EventChange>();
        let (upd_tx, upd_rx) = mpsc::channel::<Snapshot>();

        let disk_w = Arc::clone(&disk);
        let wakeups_w = Arc::clone(&wakeups);
        let handle = std::thread::spawn(move || {
            run_agenda_worker(
                &cmd_rx,
                &upd_tx,
                Duration::from_millis(15),
                || disk_w.lock().unwrap_or_else(std::sync::PoisonError::into_inner).1,
                || -> Result<Vec<Event>, std::io::Error> {
                    Ok(disk_w.lock().unwrap_or_else(std::sync::PoisonError::into_inner).0.clone())
                },
                |events| -> Result<(), std::io::Error> {
                    let mut guard =
                        disk_w.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    guard.0 = events.to_vec();
                    guard.1.0 = Some(SystemTime::now());
                    Ok(())
                },
                calendars::defaults,
                || {
                    wakeups_w.fetch_add(1, Ordering::Relaxed);
                },
            );
        });

        let initial = upd_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(initial.events.len(), 1);
        assert_eq!(initial.events[0].title, "First");

        cmd_tx
            .send(Box::new(|events| {
                events[0].done = true;
            }))
            .unwrap();
        let mutated = upd_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(mutated.events[0].done);

        // Simulate external disk edit updating both content and mtime stamp.
        {
            let mut guard = disk.lock().unwrap();
            guard.0.push(sample_event("2", "External"));
            guard.1.0 = Some(UNIX_EPOCH + Duration::from_secs(42));
        }
        let reloaded = upd_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(reloaded.events.len(), 2);
        assert_eq!(reloaded.events[1].title, "External");
        assert!(wakeups.load(Ordering::Relaxed) >= 3);

        drop(cmd_tx);
        handle.join().unwrap();
    }
}
