use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use notify::event::{ModifyKind, RenameMode};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::error::VaultError;
use crate::path::VaultPath;

/// A change in the vault, made outside Vitric or by Vitric itself.
///
/// Hidden paths (for example `.trash/` and Vitric's temp files) never appear.
/// A move from a hidden path to a visible path, as in an atomic save by Vitric or another
/// editor, arrives as `Modified` of the visible path.
/// A move from a visible path to a hidden path, as in a move to `.trash/`, arrives as `Removed`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VaultEvent {
    Created(VaultPath),
    Removed(VaultPath),
    Modified(VaultPath),
    Renamed {
        from: VaultPath,
        to: VaultPath,
    },
    /// The watcher lost events. Scan the full vault again, and hash each open file again.
    Rescan,
}

/// The watcher collects events for this long without a new event, then sends the batch.
const BATCH_WINDOW: Duration = Duration::from_millis(50);
/// A rename "from" with no "to" after this time is a move out of the vault.
const RENAME_PAIR_WINDOW: Duration = Duration::from_millis(100);

/// Watches a vault. Dropping it stops the watch.
pub struct VaultWatcher {
    _watcher: RecommendedWatcher,
    events: Receiver<VaultEvent>,
}

impl VaultWatcher {
    pub(crate) fn start(root: PathBuf) -> Result<VaultWatcher, VaultError> {
        let (raw_tx, raw_rx) = mpsc::channel::<notify::Result<Event>>();
        let (tx, events) = mpsc::channel();
        let mut watcher = notify::recommended_watcher(raw_tx)?;
        watcher.watch(&root, RecursiveMode::Recursive)?;
        std::thread::Builder::new()
            .name("vitric-watcher".into())
            .spawn(move || translate_loop(Translator::new(root), raw_rx, tx))
            .map_err(|source| VaultError::Io {
                path: PathBuf::from("vitric-watcher thread"),
                source,
            })?;
        Ok(VaultWatcher {
            _watcher: watcher,
            events,
        })
    }

    pub fn events(&self) -> &Receiver<VaultEvent> {
        &self.events
    }
}

/// Reads raw notify events, translates them, and sends them in batches. It stops when the
/// watcher is dropped or when nobody receives the events.
fn translate_loop(
    mut translator: Translator,
    raw: Receiver<notify::Result<Event>>,
    out: Sender<VaultEvent>,
) {
    let mut batch = Vec::new();
    loop {
        match raw.recv_timeout(BATCH_WINDOW) {
            Ok(Ok(event)) => batch.extend(translator.on_event(event, Instant::now())),
            Ok(Err(_)) => batch.push(VaultEvent::Rescan),
            Err(RecvTimeoutError::Timeout) => {
                batch.extend(translator.on_tick(Instant::now()));
                if send_batch(&out, &mut batch).is_err() {
                    return;
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                let _ = send_batch(&out, &mut batch);
                return;
            }
        }
    }
}

/// Sends the batch without repeated `Modified` events for the same path.
fn send_batch(out: &Sender<VaultEvent>, batch: &mut Vec<VaultEvent>) -> Result<(), ()> {
    let mut sent: Vec<VaultEvent> = Vec::new();
    for event in batch.drain(..) {
        if matches!(event, VaultEvent::Modified(_)) && sent.contains(&event) {
            continue;
        }
        out.send(event.clone()).map_err(drop)?;
        sent.push(event);
    }
    Ok(())
}

struct PendingFrom {
    /// `None` when the old path is hidden or outside the vault.
    path: Option<VaultPath>,
    raw: PathBuf,
    since: Instant,
}

/// Turns notify events into `VaultEvent`s. It pairs rename "from" and "to" events:
/// Windows and Linux send them as two events. Linux also sends one event with both paths,
/// and the translator drops that one when it already paired the two.
pub(crate) struct Translator {
    root: PathBuf,
    pending_from: Option<PendingFrom>,
    last_pair: Option<(PathBuf, PathBuf)>,
}

impl Translator {
    pub(crate) fn new(root: PathBuf) -> Self {
        Self {
            root,
            pending_from: None,
            last_pair: None,
        }
    }

    fn visible(&self, raw: &Path) -> Option<VaultPath> {
        VaultPath::from_fs_path(&self.root, raw).filter(|p| !p.is_hidden())
    }

    pub(crate) fn on_tick(&mut self, now: Instant) -> Vec<VaultEvent> {
        match &self.pending_from {
            Some(p) if now.saturating_duration_since(p.since) >= RENAME_PAIR_WINDOW => {
                self.flush_pending()
            }
            _ => Vec::new(),
        }
    }

    fn flush_pending(&mut self) -> Vec<VaultEvent> {
        match self.pending_from.take() {
            Some(PendingFrom {
                path: Some(path), ..
            }) => vec![VaultEvent::Removed(path)],
            _ => Vec::new(),
        }
    }

    pub(crate) fn on_event(&mut self, event: Event, now: Instant) -> Vec<VaultEvent> {
        if event.need_rescan() {
            self.pending_from = None;
            return vec![VaultEvent::Rescan];
        }
        match event.kind {
            EventKind::Modify(ModifyKind::Name(RenameMode::From)) => {
                let out = self.flush_pending();
                if let Some(raw) = event.paths.into_iter().next() {
                    self.pending_from = Some(PendingFrom {
                        path: self.visible(&raw),
                        raw,
                        since: now,
                    });
                }
                out
            }
            EventKind::Modify(ModifyKind::Name(RenameMode::To)) => {
                let Some(raw_to) = event.paths.into_iter().next() else {
                    return Vec::new();
                };
                match self.pending_from.take() {
                    Some(from) => {
                        self.last_pair = Some((from.raw.clone(), raw_to.clone()));
                        self.rename(from.path, self.visible(&raw_to))
                    }
                    None => self
                        .visible(&raw_to)
                        .map(VaultEvent::Created)
                        .into_iter()
                        .collect(),
                }
            }
            EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => {
                let [raw_from, raw_to] = event.paths.as_slice() else {
                    return Vec::new();
                };
                if self.last_pair.as_ref() == Some(&(raw_from.clone(), raw_to.clone())) {
                    return Vec::new();
                }
                let mut out = self.flush_pending();
                out.extend(self.rename(self.visible(raw_from), self.visible(raw_to)));
                out
            }
            EventKind::Modify(ModifyKind::Name(_)) => {
                // macOS sends renames without a direction. Ask the disk.
                let mut out = self.flush_pending();
                for raw in &event.paths {
                    if let Some(path) = self.visible(raw) {
                        out.push(if raw.exists() {
                            VaultEvent::Created(path)
                        } else {
                            VaultEvent::Removed(path)
                        });
                    }
                }
                out
            }
            EventKind::Access(_) => Vec::new(),
            kind => {
                let mut out = self.flush_pending();
                for raw in &event.paths {
                    if let Some(path) = self.visible(raw) {
                        out.push(match kind {
                            EventKind::Create(_) => VaultEvent::Created(path),
                            EventKind::Remove(_) => VaultEvent::Removed(path),
                            _ => VaultEvent::Modified(path),
                        });
                    }
                }
                out
            }
        }
    }

    fn rename(&self, from: Option<VaultPath>, to: Option<VaultPath>) -> Vec<VaultEvent> {
        match (from, to) {
            (Some(from), Some(to)) => vec![VaultEvent::Renamed { from, to }],
            (Some(from), None) => vec![VaultEvent::Removed(from)],
            (None, Some(to)) => vec![VaultEvent::Modified(to)],
            (None, None) => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use notify::event::{CreateKind, DataChange, Flag, RemoveKind};

    use super::*;

    fn vp(path: &str) -> VaultPath {
        VaultPath::new(path).unwrap()
    }

    fn root() -> PathBuf {
        PathBuf::from("/vault")
    }

    fn ev(kind: EventKind, paths: &[&str]) -> Event {
        paths
            .iter()
            .fold(Event::new(kind), |e, p| e.add_path(root().join(p)))
    }

    fn rename(mode: RenameMode, paths: &[&str]) -> Event {
        ev(EventKind::Modify(ModifyKind::Name(mode)), paths)
    }

    #[test]
    fn create_modify_remove() {
        let mut t = Translator::new(root());
        let now = Instant::now();
        assert_eq!(
            t.on_event(ev(EventKind::Create(CreateKind::File), &["a.md"]), now),
            vec![VaultEvent::Created(vp("a.md"))]
        );
        assert_eq!(
            t.on_event(
                ev(
                    EventKind::Modify(ModifyKind::Data(DataChange::Any)),
                    &["a.md"]
                ),
                now
            ),
            vec![VaultEvent::Modified(vp("a.md"))]
        );
        assert_eq!(
            t.on_event(ev(EventKind::Remove(RemoveKind::File), &["a.md"]), now),
            vec![VaultEvent::Removed(vp("a.md"))]
        );
    }

    #[test]
    fn hidden_and_outside_paths_are_dropped() {
        let mut t = Translator::new(root());
        let now = Instant::now();
        let create = EventKind::Create(CreateKind::File);
        assert!(
            t.on_event(ev(create, &[".trash/a.md", "x/.git/HEAD"]), now)
                .is_empty()
        );
        let outside = Event::new(create).add_path(PathBuf::from("/elsewhere/a.md"));
        assert!(t.on_event(outside, now).is_empty());
    }

    #[test]
    fn from_then_to_is_one_rename_and_both_is_not_repeated() {
        let mut t = Translator::new(root());
        let now = Instant::now();
        assert!(
            t.on_event(rename(RenameMode::From, &["a.md"]), now)
                .is_empty()
        );
        assert_eq!(
            t.on_event(rename(RenameMode::To, &["b.md"]), now),
            vec![VaultEvent::Renamed {
                from: vp("a.md"),
                to: vp("b.md")
            }]
        );
        assert!(
            t.on_event(rename(RenameMode::Both, &["a.md", "b.md"]), now)
                .is_empty()
        );
    }

    #[test]
    fn both_alone_is_a_rename() {
        let mut t = Translator::new(root());
        assert_eq!(
            t.on_event(rename(RenameMode::Both, &["a.md", "b.md"]), Instant::now()),
            vec![VaultEvent::Renamed {
                from: vp("a.md"),
                to: vp("b.md")
            }]
        );
    }

    #[test]
    fn atomic_save_from_a_hidden_temp_file_is_a_modify() {
        let mut t = Translator::new(root());
        let now = Instant::now();
        assert!(
            t.on_event(rename(RenameMode::From, &[".a.md.vitric-tmp-1-0"]), now)
                .is_empty()
        );
        assert_eq!(
            t.on_event(rename(RenameMode::To, &["a.md"]), now),
            vec![VaultEvent::Modified(vp("a.md"))]
        );
    }

    #[test]
    fn move_to_the_trash_is_a_remove() {
        let mut t = Translator::new(root());
        let now = Instant::now();
        assert!(
            t.on_event(rename(RenameMode::From, &["a.md"]), now)
                .is_empty()
        );
        assert_eq!(
            t.on_event(rename(RenameMode::To, &[".trash/a.md"]), now),
            vec![VaultEvent::Removed(vp("a.md"))]
        );
    }

    #[test]
    fn unpaired_from_is_a_remove_after_the_window() {
        let mut t = Translator::new(root());
        let now = Instant::now();
        assert!(
            t.on_event(rename(RenameMode::From, &["a.md"]), now)
                .is_empty()
        );
        assert!(t.on_tick(now + Duration::from_millis(10)).is_empty());
        assert_eq!(
            t.on_tick(now + RENAME_PAIR_WINDOW),
            vec![VaultEvent::Removed(vp("a.md"))]
        );
    }

    #[test]
    fn unpaired_from_is_a_remove_when_another_event_comes() {
        let mut t = Translator::new(root());
        let now = Instant::now();
        t.on_event(rename(RenameMode::From, &["a.md"]), now);
        assert_eq!(
            t.on_event(ev(EventKind::Create(CreateKind::File), &["c.md"]), now),
            vec![
                VaultEvent::Removed(vp("a.md")),
                VaultEvent::Created(vp("c.md"))
            ]
        );
    }

    #[test]
    fn rescan_flag() {
        let mut t = Translator::new(root());
        let event = Event::new(EventKind::Other).set_flag(Flag::Rescan);
        assert_eq!(t.on_event(event, Instant::now()), vec![VaultEvent::Rescan]);
    }

    #[test]
    fn batch_drops_repeated_modifies() {
        let (tx, rx) = mpsc::channel();
        let mut batch = vec![
            VaultEvent::Modified(vp("a.md")),
            VaultEvent::Modified(vp("a.md")),
            VaultEvent::Created(vp("b.md")),
            VaultEvent::Modified(vp("a.md")),
        ];
        send_batch(&tx, &mut batch).unwrap();
        drop(tx);
        assert_eq!(
            rx.iter().collect::<Vec<_>>(),
            vec![
                VaultEvent::Modified(vp("a.md")),
                VaultEvent::Created(vp("b.md"))
            ]
        );
    }
}

/// The watcher on a real folder. The tests wait for a condition, with a time limit.
/// They do not use a fixed sleep.
#[cfg(test)]
mod fs_tests {
    use std::sync::mpsc::Receiver;
    use std::time::{Duration, Instant};

    use crate::testutil::TempDir;
    use crate::{Vault, VaultEvent, VaultPath};

    fn vp(path: &str) -> VaultPath {
        VaultPath::new(path).unwrap()
    }

    /// Receives events until one matches `want`, for at most 5 s.
    fn wait_for(
        events: &Receiver<VaultEvent>,
        want: impl Fn(&VaultEvent) -> bool,
    ) -> Vec<VaultEvent> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut seen = Vec::new();
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match events.recv_timeout(left) {
                Ok(event) => {
                    let done = want(&event);
                    seen.push(event);
                    if done {
                        return seen;
                    }
                }
                Err(_) => break,
            }
        }
        panic!("the expected event did not arrive in 5 s. Events seen: {seen:?}");
    }

    #[test]
    fn reports_create_modify_and_remove() {
        let dir = TempDir::new();
        let vault = Vault::open(dir.path()).unwrap();
        let watcher = vault.watch().unwrap();
        let file = vault.root().join("a.md");

        std::fs::write(&file, "one").unwrap();
        wait_for(watcher.events(), |e| *e == VaultEvent::Created(vp("a.md")));

        std::fs::write(&file, "two").unwrap();
        wait_for(watcher.events(), |e| *e == VaultEvent::Modified(vp("a.md")));

        std::fs::remove_file(&file).unwrap();
        wait_for(watcher.events(), |e| *e == VaultEvent::Removed(vp("a.md")));
    }

    #[test]
    fn reports_a_rename_inside_the_vault() {
        let dir = TempDir::new();
        std::fs::write(dir.path().join("a.md"), "x").unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        let watcher = vault.watch().unwrap();

        std::fs::rename(vault.root().join("a.md"), vault.root().join("b.md")).unwrap();
        // macOS reports renames without a direction, so there it gives Created(b.md).
        let renamed = VaultEvent::Renamed {
            from: vp("a.md"),
            to: vp("b.md"),
        };
        wait_for(watcher.events(), |e| {
            *e == renamed || *e == VaultEvent::Created(vp("b.md"))
        });
    }

    #[test]
    fn own_atomic_write_never_shows_the_temp_file() {
        let dir = TempDir::new();
        std::fs::write(dir.path().join("a.md"), "x").unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        let watcher = vault.watch().unwrap();

        vault.write_note(&vp("a.md"), b"new text").unwrap();
        let seen = wait_for(
            watcher.events(),
            |e| matches!(e, VaultEvent::Modified(p) | VaultEvent::Created(p) if *p == vp("a.md")),
        );
        assert!(
            seen.iter()
                .all(|e| !format!("{e:?}").contains("vitric-tmp")),
            "{seen:?}"
        );
    }

    #[test]
    fn trash_is_a_remove() {
        let dir = TempDir::new();
        std::fs::write(dir.path().join("a.md"), "x").unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        let watcher = vault.watch().unwrap();

        vault.trash(&vp("a.md")).unwrap();
        wait_for(watcher.events(), |e| *e == VaultEvent::Removed(vp("a.md")));
    }
}
