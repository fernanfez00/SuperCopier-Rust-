//! Pruebas de integración del motor de copia (se ejecutan en cualquier SO).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime};

use supercopier::common::*;
use supercopier::copier::*;
use supercopier::lists::*;

static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct Tmp(PathBuf);

impl Tmp {
    fn new() -> Tmp {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let p = std::env::temp_dir().join(format!("sc2rs_test_{}_{}", std::process::id(), n));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
    fn p(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

#[derive(Default)]
struct Ev {
    collision: Option<CollisionAction>,
    error: Option<CopyErrorAction>,
    collisions: Vec<PathBuf>,
    errors: Vec<String>,
    generic: Vec<String>,
    progress_calls: usize,
    cancel_after_blocks: Option<usize>,
    started: Vec<String>,
}

impl CopyEvents for Ev {
    fn on_file_collision(&mut self, info: &CollisionInfo) -> CollisionDecision {
        self.collisions.push(info.dest.clone());
        CollisionDecision::new(self.collision.unwrap_or(CollisionAction::Skip))
    }
    fn on_copy_error(&mut self, info: &CopyErrorInfo) -> CopyErrorAction {
        self.errors.push(info.text.clone());
        self.error.unwrap_or(CopyErrorAction::Skip)
    }
    fn on_generic_error(&mut self, action: &str, target: &Path, error: &str) {
        self.generic
            .push(format!("{action}:{}:{error}", target.display()));
    }
    fn on_copy_progress(&mut self, _p: &Progress<'_>) -> bool {
        self.progress_calls += 1;
        match self.cancel_after_blocks {
            Some(n) => self.progress_calls < n,
            None => true,
        }
    }
    fn on_file_start(&mut self, src: &Path, _d: &Path, _s: i64, _i: u32, _n: u32) {
        self.started
            .push(src.file_name().unwrap().to_string_lossy().into_owned());
    }
}

fn make_tree(t: &Tmp) {
    fs::create_dir_all(t.p("src/sub/deeper")).unwrap();
    fs::create_dir_all(t.p("src/empty")).unwrap();
    fs::write(t.p("src/a.txt"), b"hello").unwrap();
    fs::write(t.p("src/sub/b.bin"), pattern(300_000, 1)).unwrap();
    fs::write(t.p("src/sub/deeper/c.dat"), pattern(70_000, 2)).unwrap();
    fs::write(t.p("src/zero.txt"), b"").unwrap();
}

fn new_copier(ev: Ev) -> Copier<Ev> {
    let mut c = Copier::new(ev);
    c.buffer_size = 16 * 1024;
    c
}

fn base(paths: &[PathBuf]) -> BaseList {
    let mut b = BaseList::new();
    for p in paths {
        b.push(BaseItem::from_path(p));
    }
    b
}

#[test]
fn copies_whole_tree_with_contents_dates_and_empty_dirs() {
    let t = Tmp::new();
    make_tree(&t);
    fs::create_dir_all(t.p("dst")).unwrap();

    let mut c = new_copier(Ev::default());
    assert!(c.add_base_list(base(&[t.p("src")]), &t.p("dst")));
    assert_eq!(c.file_list.len(), 4);
    let sum = c.run();

    assert!(!sum.cancelled);
    assert_eq!(sum.copied_count, 4);
    assert_eq!(fs::read(t.p("dst/src/a.txt")).unwrap(), b"hello");
    assert_eq!(
        fs::read(t.p("dst/src/sub/b.bin")).unwrap(),
        pattern(300_000, 1)
    );
    assert_eq!(
        fs::read(t.p("dst/src/sub/deeper/c.dat")).unwrap(),
        pattern(70_000, 2)
    );
    assert_eq!(fs::metadata(t.p("dst/src/zero.txt")).unwrap().len(), 0);
    assert!(
        t.p("dst/src/empty").is_dir(),
        "los directorios vacíos se crean"
    );
    assert!(t.p("src/a.txt").exists(), "copiar no borra el origen");
    // la fecha de modificación se conserva
    let m1 = fs::metadata(t.p("src/sub/b.bin"))
        .unwrap()
        .modified()
        .unwrap();
    let m2 = fs::metadata(t.p("dst/src/sub/b.bin"))
        .unwrap()
        .modified()
        .unwrap();
    let diff = m1.duration_since(m2).unwrap_or_else(|e| e.duration());
    assert!(diff < Duration::from_secs(2));
    assert!(c.events.generic.is_empty(), "{:?}", c.events.generic);
}

#[test]
fn move_deletes_source_files_and_dirs() {
    let t = Tmp::new();
    make_tree(&t);
    fs::create_dir_all(t.p("dst")).unwrap();

    let mut c = new_copier(Ev::default());
    c.is_move = true;
    assert!(c.add_base_list(base(&[t.p("src")]), &t.p("dst")));
    c.run();

    assert_eq!(
        fs::read(t.p("dst/src/sub/b.bin")).unwrap(),
        pattern(300_000, 1)
    );
    assert!(!t.p("src/a.txt").exists());
    assert!(!t.p("src/sub/deeper").exists());
    assert!(t.p("dst/src/empty").is_dir());
}

#[test]
fn collision_actions() {
    for (action, expect_dst, expect_extra) in [
        (CollisionAction::Skip, &b"OLD"[..], None),
        (CollisionAction::Overwrite, &b"NEW"[..], None),
        (
            CollisionAction::RenameNew,
            &b"OLD"[..],
            Some(("f_New1.txt", &b"NEW"[..])),
        ),
        (
            CollisionAction::RenameOld,
            &b"NEW"[..],
            Some(("f_Old1.txt", &b"OLD"[..])),
        ),
    ] {
        let t = Tmp::new();
        fs::create_dir_all(t.p("src")).unwrap();
        fs::create_dir_all(t.p("dst")).unwrap();
        fs::write(t.p("src/f.txt"), b"NEW").unwrap();
        fs::write(t.p("dst/f.txt"), b"OLD").unwrap();

        let mut c = new_copier(Ev {
            collision: Some(action),
            ..Default::default()
        });
        c.add_base_list(base(&[t.p("src/f.txt")]), &t.p("dst"));
        c.run();

        assert_eq!(c.events.collisions.len(), 1, "{action:?}");
        assert_eq!(
            fs::read(t.p("dst/f.txt")).unwrap(),
            expect_dst,
            "{action:?}"
        );
        if let Some((name, content)) = expect_extra {
            assert_eq!(
                fs::read(t.p(&format!("dst/{name}"))).unwrap(),
                content,
                "{action:?}"
            );
        }
    }
}

#[test]
fn overwrite_if_different_skips_identical_files() {
    let t = Tmp::new();
    fs::create_dir_all(t.p("src")).unwrap();
    fs::create_dir_all(t.p("dst")).unwrap();
    fs::write(t.p("src/same.txt"), b"abc").unwrap();
    fs::write(t.p("src/diff.txt"), b"1234").unwrap();

    // primera copia normal
    let mut c = new_copier(Ev::default());
    c.add_base_list(
        base(&[t.p("src/same.txt"), t.p("src/diff.txt")]),
        &t.p("dst"),
    );
    c.run();
    // se cambia uno de los dos orígenes
    fs::write(t.p("src/diff.txt"), b"12345678").unwrap();

    let mut c = new_copier(Ev {
        collision: Some(CollisionAction::OverwriteIfDifferent),
        ..Default::default()
    });
    c.add_base_list(
        base(&[t.p("src/same.txt"), t.p("src/diff.txt")]),
        &t.p("dst"),
    );
    let s = c.run();
    assert_eq!(c.events.collisions.len(), 2);
    assert_eq!(fs::read(t.p("dst/diff.txt")).unwrap(), b"12345678");
    // el idéntico se omitió: cuenta como omitido, no como copiado
    assert_eq!(s.skipped_size, 3);
    assert_eq!(s.copied_size, 8);
}

#[test]
fn copy_onto_itself_renames_automatically() {
    let t = Tmp::new();
    fs::create_dir_all(t.p("d")).unwrap();
    fs::write(t.p("d/x.txt"), b"data").unwrap();
    let mut c = new_copier(Ev::default());
    c.add_base_list(base(&[t.p("d/x.txt")]), &t.p("d"));
    c.run();
    assert_eq!(fs::read(t.p("d/Copy of x.txt")).unwrap(), b"data");
    assert_eq!(fs::read(t.p("d/x.txt")).unwrap(), b"data");
    // segunda vez: "Copy (2) of"
    let mut c = new_copier(Ev::default());
    c.add_base_list(base(&[t.p("d/x.txt")]), &t.p("d"));
    c.run();
    assert!(t.p("d/Copy (2) of x.txt").exists());
}

#[test]
fn resume_continues_partial_file() {
    let t = Tmp::new();
    fs::create_dir_all(t.p("src")).unwrap();
    fs::create_dir_all(t.p("dst")).unwrap();
    let data = pattern(200_000, 7);
    fs::write(t.p("src/big.bin"), &data).unwrap();

    // destino parcial: primera mitad, con la misma fecha que el origen
    fs::write(t.p("dst/big.bin"), &data[..80_000]).unwrap();
    let mt = fs::metadata(t.p("src/big.bin"))
        .unwrap()
        .modified()
        .unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(t.p("dst/big.bin"))
        .unwrap()
        .set_modified(mt)
        .unwrap();

    let mut c = new_copier(Ev {
        collision: Some(CollisionAction::Resume),
        ..Default::default()
    });
    c.add_base_list(base(&[t.p("src/big.bin")]), &t.p("dst"));
    let s = c.run();

    assert_eq!(fs::read(t.p("dst/big.bin")).unwrap(), data);
    assert_eq!(s.skipped_size, 80_000);
    assert_eq!(s.copied_size, 120_000);
}

#[test]
fn resume_with_different_age_overwrites_unless_no_age_verification() {
    let t = Tmp::new();
    fs::create_dir_all(t.p("src")).unwrap();
    fs::create_dir_all(t.p("dst")).unwrap();
    let data = pattern(100_000, 9);
    fs::write(t.p("src/f.bin"), &data).unwrap();
    fs::write(t.p("dst/f.bin"), &data[..30_000]).unwrap();
    // fecha del destino muy distinta
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
    fs::OpenOptions::new()
        .write(true)
        .open(t.p("dst/f.bin"))
        .unwrap()
        .set_modified(old)
        .unwrap();

    let mut c = new_copier(Ev {
        collision: Some(CollisionAction::Resume),
        ..Default::default()
    });
    c.add_base_list(base(&[t.p("src/f.bin")]), &t.p("dst"));
    let s = c.run();
    assert_eq!(fs::read(t.p("dst/f.bin")).unwrap(), data);
    assert_eq!(
        s.skipped_size, 0,
        "sin coincidir la fecha no se reanuda: se reescribe entero"
    );

    // con resume_no_age_verification sí se reanuda
    fs::write(t.p("dst/f.bin"), &data[..30_000]).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(t.p("dst/f.bin"))
        .unwrap()
        .set_modified(old)
        .unwrap();
    let mut c = new_copier(Ev {
        collision: Some(CollisionAction::Resume),
        ..Default::default()
    });
    c.resume_no_age_verification = true;
    c.add_base_list(base(&[t.p("src/f.bin")]), &t.p("dst"));
    let s = c.run();
    assert_eq!(fs::read(t.p("dst/f.bin")).unwrap(), data);
    assert_eq!(s.skipped_size, 30_000);
}

#[test]
fn cancel_removes_unfinished_copy() {
    let t = Tmp::new();
    fs::create_dir_all(t.p("src")).unwrap();
    fs::create_dir_all(t.p("dst")).unwrap();
    fs::write(t.p("src/big.bin"), pattern(1_000_000, 3)).unwrap();

    let mut c = new_copier(Ev {
        cancel_after_blocks: Some(3),
        ..Default::default()
    });
    c.add_base_list(base(&[t.p("src/big.bin")]), &t.p("dst"));
    let s = c.run();
    assert!(s.cancelled);
    assert!(!t.p("dst/big.bin").exists(), "la copia incompleta se borra");

    // con keep_unfinished se conserva con el tamaño realmente escrito
    let mut c = new_copier(Ev {
        cancel_after_blocks: Some(3),
        ..Default::default()
    });
    c.delete_unfinished_copies = false;
    c.add_base_list(base(&[t.p("src/big.bin")]), &t.p("dst"));
    c.run();
    let len = fs::metadata(t.p("dst/big.bin")).unwrap().len();
    assert!(len > 0 && len < 1_000_000, "len={len}");
    assert_eq!(len % (16 * 1024), 0);
}

#[test]
fn copy_error_actions() {
    for (action, expect_errors, expect_present) in [
        (CopyErrorAction::Skip, 1usize, false),
        (CopyErrorAction::Cancel, 1, false),
    ] {
        let t = Tmp::new();
        fs::create_dir_all(t.p("src")).unwrap();
        fs::create_dir_all(t.p("dst")).unwrap();
        fs::write(t.p("src/gone.txt"), b"x").unwrap();
        fs::write(t.p("src/ok.txt"), b"fine").unwrap();

        let mut c = new_copier(Ev {
            error: Some(action),
            ..Default::default()
        });
        c.add_base_list(base(&[t.p("src/gone.txt"), t.p("src/ok.txt")]), &t.p("dst"));
        fs::remove_file(t.p("src/gone.txt")).unwrap(); // desaparece tras listar
        let s = c.run();
        assert_eq!(c.events.errors.len(), expect_errors, "{action:?}");
        assert_eq!(s.cancelled, action == CopyErrorAction::Cancel);
        assert_eq!(t.p("dst/ok.txt").exists(), action == CopyErrorAction::Skip);
        assert_eq!(t.p("dst/gone.txt").exists(), expect_present);
    }
}

#[test]
fn error_end_of_list_requeues_the_file() {
    let t = Tmp::new();
    fs::create_dir_all(t.p("src")).unwrap();
    fs::create_dir_all(t.p("dst")).unwrap();
    fs::write(t.p("src/late.txt"), b"later").unwrap();
    fs::write(t.p("src/z.txt"), b"zzz").unwrap();

    struct Late {
        src: PathBuf,
        tries: usize,
    }
    impl CopyEvents for Late {
        fn on_copy_error(&mut self, _i: &CopyErrorInfo) -> CopyErrorAction {
            self.tries += 1;
            // el fichero "aparece" antes de volver a intentarlo
            fs::write(&self.src, b"later").unwrap();
            CopyErrorAction::EndOfList
        }
    }
    let mut c = Copier::new(Late {
        src: t.p("src/late.txt"),
        tries: 0,
    });
    c.add_base_list(base(&[t.p("src/late.txt"), t.p("src/z.txt")]), &t.p("dst"));
    fs::remove_file(t.p("src/late.txt")).unwrap();
    let s = c.run();
    assert_eq!(c.events.tries, 1);
    assert_eq!(fs::read(t.p("dst/late.txt")).unwrap(), b"later");
    assert_eq!(fs::read(t.p("dst/z.txt")).unwrap(), b"zzz");
    assert!(!s.cancelled);
}

#[test]
fn retry_then_succeeds() {
    let t = Tmp::new();
    fs::create_dir_all(t.p("src")).unwrap();
    fs::create_dir_all(t.p("dst")).unwrap();
    fs::write(t.p("src/r.txt"), b"retry-me").unwrap();

    struct Retry {
        src: PathBuf,
        n: usize,
    }
    impl CopyEvents for Retry {
        fn on_copy_error(&mut self, _i: &CopyErrorInfo) -> CopyErrorAction {
            self.n += 1;
            fs::write(&self.src, b"retry-me").unwrap();
            CopyErrorAction::Retry
        }
    }
    let mut c = Copier::new(Retry {
        src: t.p("src/r.txt"),
        n: 0,
    });
    c.error_retry_interval_ms = 10;
    c.add_base_list(base(&[t.p("src/r.txt")]), &t.p("dst"));
    fs::remove_file(t.p("src/r.txt")).unwrap();
    let s = c.run();
    assert_eq!(c.events.n, 1);
    assert_eq!(fs::read(t.p("dst/r.txt")).unwrap(), b"retry-me");
    assert_eq!(s.copied_count, 1);
    assert_eq!(
        s.copied_size, 8,
        "tras un reintento los contadores no se duplican"
    );
}

#[test]
fn saved_list_can_be_loaded_and_run() {
    let t = Tmp::new();
    make_tree(&t);
    fs::create_dir_all(t.p("dst")).unwrap();

    let mut c = new_copier(Ev::default());
    c.add_base_list(base(&[t.p("src")]), &t.p("dst"));
    let mut buf = Vec::new();
    c.save_to_stream(&mut buf).unwrap();

    let mut c2 = new_copier(Ev::default());
    c2.load_from_stream(&mut buf.as_slice()).unwrap();
    assert_eq!(c2.file_list.len(), 4);
    let s = c2.run();
    assert_eq!(s.copied_count, 4);
    assert_eq!(
        fs::read(t.p("dst/src/sub/b.bin")).unwrap(),
        pattern(300_000, 1)
    );
    assert!(t.p("dst/src/empty").is_dir());
}

#[test]
fn throttle_limits_speed() {
    let t = Tmp::new();
    fs::create_dir_all(t.p("src")).unwrap();
    fs::create_dir_all(t.p("dst")).unwrap();
    fs::write(t.p("src/t.bin"), pattern(160 * 1024, 5)).unwrap();

    let mut c = new_copier(Ev::default());
    c.buffer_size = 16 * 1024;
    c.throttle_enabled = true;
    c.throttle_speed_limit_kb = 64; // 64 KB/s
    c.throttle_interval_ms = 250; // 16 KB por intervalo => 1 bloque cada 250 ms
    c.add_base_list(base(&[t.p("src/t.bin")]), &t.p("dst"));
    let t0 = Instant::now();
    c.run();
    let el = t0.elapsed();
    // 160 KB a 64 KB/s son ~2.5 s; se acepta cualquier valor claramente limitado
    assert!(el >= Duration::from_millis(1500), "tardó solo {el:?}");
    assert_eq!(fs::read(t.p("dst/t.bin")).unwrap(), pattern(160 * 1024, 5));
}

#[test]
fn remove_last_base_list_drops_only_last_batch() {
    let t = Tmp::new();
    make_tree(&t);
    fs::create_dir_all(t.p("dst")).unwrap();
    fs::write(t.p("one.txt"), b"1").unwrap();

    let mut c = new_copier(Ev::default());
    c.add_base_list(base(&[t.p("one.txt")]), &t.p("dst"));
    c.add_base_list(base(&[t.p("src")]), &t.p("dst"));
    assert_eq!(c.file_list.len(), 5);
    c.remove_last_base_list();
    assert_eq!(c.file_list.len(), 1);
    assert_eq!(c.file_list.total_count, 1);
}

#[test]
fn pause_flag_blocks_until_cleared() {
    let t = Tmp::new();
    fs::create_dir_all(t.p("src")).unwrap();
    fs::create_dir_all(t.p("dst")).unwrap();
    fs::write(t.p("src/p.txt"), b"pause").unwrap();
    let mut c = new_copier(Ev::default());
    c.add_base_list(base(&[t.p("src/p.txt")]), &t.p("dst"));
    let pause = c.pause_handle();
    pause.store(true, Ordering::Relaxed);
    let h = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        pause.store(false, Ordering::Relaxed);
    });
    let t0 = Instant::now();
    c.run();
    h.join().unwrap();
    assert!(t0.elapsed() >= Duration::from_millis(250));
    assert_eq!(fs::read(t.p("dst/p.txt")).unwrap(), b"pause");
}

#[test]
fn live_throttle_and_pending_hooks() {
    let t = Tmp::new();
    fs::create_dir_all(t.p("src")).unwrap();
    fs::create_dir_all(t.p("dst")).unwrap();
    for i in 0..5 {
        fs::write(t.p(&format!("src/f{i}.bin")), pattern(40_000, i)).unwrap();
    }
    #[derive(Default)]
    struct Hooks {
        throttle_calls: usize,
        pending_sizes: Vec<usize>,
    }
    impl CopyEvents for Hooks {
        fn throttle(&mut self) -> Option<(bool, i64)> {
            self.throttle_calls += 1;
            Some((false, 1))
        }
        fn wants_pending(&self) -> bool {
            true
        }
        fn on_pending(&mut self, items: &[PendingItem]) {
            self.pending_sizes.push(items.len());
        }
    }
    let mut c = Copier::new(Hooks::default());
    c.throttle_enabled = true; // el gancho lo desactiva en vivo
    c.throttle_speed_limit_kb = 1;
    let (cancel, pause) = (c.cancel_handle(), c.pause_handle());
    c.set_handles(cancel, pause);
    let paths: Vec<PathBuf> = (0..5).map(|i| t.p(&format!("src/f{i}.bin"))).collect();
    c.add_base_list(base(&paths), &t.p("dst"));
    let t0 = Instant::now();
    c.run();
    assert!(
        t0.elapsed() < Duration::from_secs(1),
        "el límite en vivo debía quedar desactivado"
    );
    assert!(c.events.throttle_calls > 0);
    assert_eq!(c.events.pending_sizes, vec![5, 4, 3, 2, 1]);
}

// ---------------------------------------------------------------- edición de la cola

#[derive(Default)]
struct Script {
    /// (llamada a `take_commands` en la que se entregan, orden)
    plan: Vec<(usize, QueueCmd)>,
    calls: usize,
    started: Vec<String>,
    skip_once: bool,
    unhold_after_starts: Option<(usize, Vec<u64>)>,
    io: Vec<(bool, Option<String>)>,
}

impl CopyEvents for Script {
    fn take_commands(&mut self) -> Vec<QueueCmd> {
        self.calls += 1;
        let now = self.calls;
        let mut out = Vec::new();
        let mut keep = Vec::new();
        for (at, c) in self.plan.drain(..) {
            if at <= now {
                out.push(c);
            } else {
                keep.push((at, c));
            }
        }
        self.plan = keep;
        if let Some((n, ids)) = &self.unhold_after_starts {
            if self.started.len() >= *n {
                out.push(QueueCmd::Hold {
                    ids: ids.clone(),
                    hold: false,
                });
                self.unhold_after_starts = None;
            }
        }
        out
    }
    fn skip_current(&mut self) -> bool {
        std::mem::take(&mut self.skip_once)
    }
    fn on_file_start(&mut self, src: &Path, _d: &Path, _s: i64, _i: u32, _n: u32) {
        self.started
            .push(src.file_name().unwrap().to_string_lossy().into_owned());
    }
    fn on_list_io(&mut self, saved: bool, _p: &Path, error: Option<String>) {
        self.io.push((saved, error));
    }
}

fn five_files(t: &Tmp) -> Vec<PathBuf> {
    fs::create_dir_all(t.p("src")).unwrap();
    fs::create_dir_all(t.p("dst")).unwrap();
    (1..=5)
        .map(|i| {
            let p = t.p(&format!("src/f{i}.bin"));
            fs::write(&p, pattern(20_000, i as u8)).unwrap();
            p
        })
        .collect()
}

#[test]
fn queue_reorder_remove_and_hold() {
    let t = Tmp::new();
    let files = five_files(&t);
    let mut c = Copier::new(Script {
        plan: vec![
            (
                1,
                QueueCmd::Move {
                    ids: vec![5],
                    to: MoveTo::Top,
                },
            ), // 5,1,2,3,4
            (1, QueueCmd::Remove(vec![2])), // 5,1,3,4
            (
                1,
                QueueCmd::Hold {
                    ids: vec![1],
                    hold: true,
                },
            ), // 1 en pausa
        ],
        unhold_after_starts: Some((3, vec![1])),
        ..Default::default()
    });
    c.buffer_size = 4096;
    c.add_base_list(base(&files), &t.p("dst"));
    assert_eq!(c.file_list.len(), 5);
    let s = c.run();

    assert!(!s.cancelled);
    assert_eq!(
        c.events.started,
        vec!["f5.bin", "f3.bin", "f4.bin", "f1.bin"]
    );
    assert!(!t.p("dst/f2.bin").exists(), "el quitado no se copia");
    for i in [1, 3, 4, 5] {
        assert_eq!(
            fs::read(t.p(&format!("dst/f{i}.bin"))).unwrap(),
            pattern(20_000, i as u8)
        );
    }
    assert_eq!(
        c.file_list.total_count, 4,
        "los totales se ajustan al quitar"
    );
}

#[test]
fn move_up_down_bottom_keep_relative_order() {
    let t = Tmp::new();
    let files = five_files(&t);
    let mut c = Copier::new(Script::default());
    c.add_base_list(base(&files), &t.p("dst"));
    let order = |c: &Copier<Script>| c.file_list.items.iter().map(|f| f.id).collect::<Vec<_>>();
    assert_eq!(order(&c), vec![1, 2, 3, 4, 5]);
    c.apply(
        QueueCmd::Move {
            ids: vec![3, 4],
            to: MoveTo::Up,
        },
        false,
    );
    assert_eq!(order(&c), vec![1, 3, 4, 2, 5]);
    c.apply(
        QueueCmd::Move {
            ids: vec![3],
            to: MoveTo::Down,
        },
        false,
    );
    assert_eq!(order(&c), vec![1, 4, 3, 2, 5]);
    c.apply(
        QueueCmd::Move {
            ids: vec![1, 4],
            to: MoveTo::Bottom,
        },
        false,
    );
    assert_eq!(order(&c), vec![3, 2, 5, 1, 4]);
    // con el primero protegido (copiándose) nada se coloca delante de él
    c.apply(
        QueueCmd::Move {
            ids: vec![4, 1],
            to: MoveTo::Top,
        },
        true,
    );
    assert_eq!(order(&c), vec![3, 1, 4, 2, 5]);
    c.apply(QueueCmd::Remove(vec![3, 5]), true);
    assert_eq!(
        order(&c),
        vec![3, 1, 4, 2]
            .into_iter()
            .filter(|&i| i != 5)
            .collect::<Vec<_>>(),
        "el protegido (3) no se quita"
    );
}

#[test]
fn skip_current_discards_partial_and_continues() {
    let t = Tmp::new();
    fs::create_dir_all(t.p("src")).unwrap();
    fs::create_dir_all(t.p("dst")).unwrap();
    fs::write(t.p("src/a_big.bin"), pattern(800_000, 1)).unwrap();
    fs::write(t.p("src/b_small.bin"), pattern(5_000, 2)).unwrap();
    let mut c = Copier::new(Script {
        skip_once: true,
        ..Default::default()
    });
    c.buffer_size = 16 * 1024;
    c.add_base_list(
        base(&[t.p("src/a_big.bin"), t.p("src/b_small.bin")]),
        &t.p("dst"),
    );
    let s = c.run();
    assert!(!s.cancelled, "saltar no es cancelar");
    assert!(
        !t.p("dst/a_big.bin").exists(),
        "la copia incompleta se descarta"
    );
    assert_eq!(fs::read(t.p("dst/b_small.bin")).unwrap(), pattern(5_000, 2));
    assert_eq!(
        s.skipped_size + s.copied_size,
        805_000,
        "lo no copiado cuenta como omitido"
    );
    assert!(s.skipped_size > 700_000);
}

#[test]
fn save_and_load_list_while_running() {
    let t = Tmp::new();
    let files = five_files(&t);
    let list = t.p("pendientes.scl");

    // se guarda la lista nada más empezar y se cancela
    let mut c = Copier::new(Script {
        plan: vec![(1, QueueCmd::Save(list.clone()))],
        ..Default::default()
    });
    c.add_base_list(base(&files), &t.p("dst"));
    c.apply(QueueCmd::Save(list.clone()), false);
    assert_eq!(c.events.io, vec![(true, None)]);
    assert!(fs::metadata(&list).unwrap().len() > 16);

    // una copia con un solo fichero carga la lista guardada y termina copiándolo todo
    fs::create_dir_all(t.p("dst2")).unwrap();
    fs::write(t.p("src/extra.bin"), b"extra").unwrap();
    let mut c2 = Copier::new(Script {
        plan: vec![(1, QueueCmd::Load(list.clone()))],
        ..Default::default()
    });
    c2.add_base_list(base(&[t.p("src/extra.bin")]), &t.p("dst2"));
    let s = c2.run();
    assert_eq!(c2.events.io, vec![(false, None)]);
    assert_eq!(s.copied_count, 6);
    // los elementos cargados conservan el destino con el que se guardaron (`dst`)
    for i in 1..=5 {
        assert_eq!(
            fs::read(t.p(&format!("dst/f{i}.bin"))).unwrap(),
            pattern(20_000, i as u8)
        );
    }
    assert_eq!(fs::read(t.p("dst2/extra.bin")).unwrap(), b"extra");

    // error al guardar en una ruta imposible
    c2.apply(QueueCmd::Save(t.p("no/existe/x.scl")), false);
    assert!(c2.events.io.last().unwrap().1.is_some());
}

#[test]
fn add_command_appends_files_mid_run() {
    let t = Tmp::new();
    let files = five_files(&t);
    fs::write(t.p("src/late.bin"), b"late").unwrap();
    let mut c = Copier::new(Script {
        plan: vec![(
            1,
            QueueCmd::Add {
                sources: vec![t.p("src/late.bin")],
                dest: t.p("dst"),
            },
        )],
        ..Default::default()
    });
    c.add_base_list(base(&files[..2]), &t.p("dst"));
    let s = c.run();
    assert_eq!(s.copied_count, 3);
    assert_eq!(fs::read(t.p("dst/late.bin")).unwrap(), b"late");
}

// ---------------------------------------------------------------------------
// Optimizaciones para USB
// ---------------------------------------------------------------------------

use supercopier::usb::UsbMode;

fn usb_copier(ev: Ev, mode: UsbMode, unbuffered: bool, flush: bool, depth: usize) -> Copier<Ev> {
    let mut c = new_copier(ev);
    c.usb_mode = mode;
    c.usb_block_size = 8192;
    c.usb_queue_depth = depth;
    c.usb_unbuffered = unbuffered;
    c.usb_flush = flush;
    c
}

#[test]
fn usb_mode_copies_every_size_exactly() {
    // tamaños alrededor de los límites de sector (4096) y de bloque (8192)
    let sizes = [
        0usize, 1, 511, 4095, 4096, 4097, 8191, 8192, 8193, 12_288, 100_000, 1_000_003,
    ];
    for (unbuffered, flush, depth) in [
        (true, true, 1),
        (true, false, 4),
        (false, true, 2),
        (false, false, 8),
    ] {
        let t = Tmp::new();
        fs::create_dir_all(t.p("src")).unwrap();
        fs::create_dir_all(t.p("dst")).unwrap();
        for (i, n) in sizes.iter().enumerate() {
            fs::write(t.p(&format!("src/f{i}.bin")), pattern(*n, i as u8)).unwrap();
        }
        let mut c = usb_copier(Ev::default(), UsbMode::Always, unbuffered, flush, depth);
        assert!(c.add_base_list(base(&[t.p("src")]), &t.p("dst")));
        let sum = c.run();
        assert!(!sum.cancelled);
        assert_eq!(sum.copied_count as usize, sizes.len());
        for (i, n) in sizes.iter().enumerate() {
            let got = fs::read(t.p(&format!("dst/src/f{i}.bin"))).unwrap();
            assert_eq!(
                got,
                pattern(*n, i as u8),
                "tamaño {n} (sin caché={unbuffered}, vaciar={flush}, cola={depth})"
            );
        }
        // la fecha de modificación también se conserva
        let m1 = fs::metadata(t.p("src/f9.bin")).unwrap().modified().unwrap();
        let m2 = fs::metadata(t.p("dst/src/f9.bin"))
            .unwrap()
            .modified()
            .unwrap();
        let d = m1
            .duration_since(m2)
            .unwrap_or_else(|e| e.duration())
            .as_secs();
        assert!(d <= 2);
    }
}

#[test]
fn usb_mode_resume_restarts_at_a_sector_boundary() {
    let t = Tmp::new();
    fs::create_dir_all(t.p("src")).unwrap();
    fs::create_dir_all(t.p("dst")).unwrap();
    let data = pattern(200_000, 7);
    fs::write(t.p("src/big.bin"), &data).unwrap();
    fs::write(t.p("dst/big.bin"), &data[..80_000]).unwrap();
    let mt = fs::metadata(t.p("src/big.bin"))
        .unwrap()
        .modified()
        .unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(t.p("dst/big.bin"))
        .unwrap()
        .set_modified(mt)
        .unwrap();

    let mut c = usb_copier(
        Ev {
            collision: Some(CollisionAction::Resume),
            ..Default::default()
        },
        UsbMode::Always,
        true,
        true,
        3,
    );
    c.add_base_list(base(&[t.p("src/big.bin")]), &t.p("dst"));
    let s = c.run();

    assert_eq!(fs::read(t.p("dst/big.bin")).unwrap(), data);
    // 80 000 B → se reanuda en el sector anterior (19 × 4096 = 77 824)
    assert_eq!(s.skipped_size, 77_824);
    assert_eq!(s.copied_size, 200_000 - 77_824);
}

#[test]
fn usb_auto_mode_without_usb_destination_behaves_normally() {
    // fuera de Windows nunca se detecta una unidad USB: el modo automático no cambia nada
    let t = Tmp::new();
    make_tree(&t);
    fs::create_dir_all(t.p("dst")).unwrap();
    let mut c = usb_copier(Ev::default(), UsbMode::Auto, true, true, 4);
    c.add_base_list(base(&[t.p("src")]), &t.p("dst"));
    let s = c.run();
    assert_eq!(s.copied_count, 4);
    assert_eq!(
        fs::read(t.p("dst/src/sub/b.bin")).unwrap(),
        pattern(300_000, 1)
    );
}

#[test]
fn usb_mode_cancel_midway_removes_partial_and_does_not_hang() {
    let t = Tmp::new();
    fs::create_dir_all(t.p("src")).unwrap();
    fs::create_dir_all(t.p("dst")).unwrap();
    fs::write(t.p("src/big.bin"), pattern(2_000_000, 3)).unwrap();
    let mut c = usb_copier(
        Ev {
            cancel_after_blocks: Some(3),
            ..Default::default()
        },
        UsbMode::Always,
        true,
        true,
        2,
    );
    c.add_base_list(base(&[t.p("src/big.bin")]), &t.p("dst"));
    let s = c.run();
    assert!(s.cancelled);
    assert!(!t.p("dst/big.bin").exists());
}
