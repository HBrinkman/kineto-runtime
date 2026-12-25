//! Damages real documents at random and plays whatever still loads.
//!
//! A `.kvk` may come from anywhere, so no file may panic, overflow the stack or
//! hang. The work runs in child processes: a stack overflow kills its process,
//! and a hang is only visible from outside.
//!
//! `KINETO_MUTATIONS` sets the number of files (default 2,000), `KINETO_SEED`
//! where the sequence starts and `KINETO_FIXTURE` which documents to damage
//! (part of a file name). A failure prints the seed that reproduces it.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use kineto_engine::format::ListenerEventKind;
use kineto_engine::player::KinetoPlayer;
use kineto_engine::render::build_render_scene;

const CHILDREN: u64 = 4;
/// What an app's own threads get on Apple platforms, with room to spare.
const STACK: usize = 512 << 10;
/// Far above what any of these files takes, even on a busy machine.
const SLOWEST: Duration = Duration::from_secs(20);

struct Random(u64);

impl Random {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 16
    }

    fn below(&mut self, limit: usize) -> usize {
        self.next() as usize % limit.max(1)
    }
}

/// A document, and where in it the interesting words are. Hitting bytes blindly
/// mostly damages an offset, and the loader refuses that before anything runs.
struct Seed {
    bytes: Vec<u8>,
    /// Words that read as an ordinary number.
    numbers: Vec<usize>,
    /// Words that point at a string: the ids that tie a document together.
    names: Vec<usize>,
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

impl Seed {
    fn new(bytes: Vec<u8>) -> Self {
        let words = || (0..bytes.len() - 4).step_by(4);
        let numbers = words()
            .filter(|at| (1e-3..1e5).contains(&f32::from_bits(word(&bytes, *at)).abs()))
            .collect();
        let names = words()
            .filter(|at| {
                let target = at + word(&bytes, *at) as usize;
                let Some(len) = bytes.get(target..target + 4).map(|_| word(&bytes, target)) else {
                    return false;
                };
                (1..64).contains(&len)
                    && bytes
                        .get(target + 4..target + 5 + len as usize)
                        .and_then(|text| text.split_last())
                        .is_some_and(|(end, text)| *end == 0 && text.iter().all(u8::is_ascii_graphic))
            })
            .collect();
        Self { bytes, numbers, names }
    }
}

fn seeds() -> Vec<Seed> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let only = std::env::var("KINETO_FIXTURE").unwrap_or_default();
    let mut paths: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "kvk"))
        .filter(|path| path.to_string_lossy().contains(&only))
        .collect();
    paths.sort();
    paths.iter().map(|path| Seed::new(std::fs::read(path).unwrap())).collect()
}

/// One to three edits: a number, a reference to another id, or raw bytes.
fn mutate(random: &mut Random, seeds: &[Seed]) -> Vec<u8> {
    const NUMBERS: [f32; 14] = [
        0.0, -0.0, -1.0, 0.5, 90.0, 1e-30, 1e9, 1e11, 1e12, -1e12,
        f32::MAX, f32::INFINITY, f32::NEG_INFINITY, f32::NAN,
    ];
    let Seed { bytes, numbers, names } = &seeds[random.below(seeds.len())];
    let mut bytes = bytes.clone();
    for _ in 0..1 + random.below(3) {
        let at = random.below(bytes.len() - 4) & !3;
        match random.below(8) {
            0..=2 if !numbers.is_empty() => {
                let at = numbers[random.below(numbers.len())];
                let value = match random.below(3) {
                    0 => -f32::from_bits(word(&bytes, at)),
                    _ => NUMBERS[random.below(NUMBERS.len())],
                };
                bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
            }
            3..=5 if !names.is_empty() => {
                // Offsets only point forwards, so take a name further on.
                let one = names[random.below(names.len())];
                let other = names[random.below(names.len())];
                let target = other + word(&bytes, other) as usize;
                if target > one {
                    let offset = (target - one) as u32;
                    bytes[one..one + 4].copy_from_slice(&offset.to_le_bytes());
                }
            }
            6 => {
                // Any word, to one a little further along or back.
                let step = (random.below(65) as i32 - 32) * 4;
                let new = word(&bytes, at).wrapping_add_signed(step);
                bytes[at..at + 4].copy_from_slice(&new.to_le_bytes());
            }
            _ => bytes[at + random.below(4)] = random.next() as u8,
        }
    }
    bytes
}

/// Everything a host does with a player. Errors are fine; panics are not.
fn exercise(bytes: Vec<u8>) -> bool {
    let Ok(mut player) = KinetoPlayer::load(bytes) else {
        return false;
    };
    let _ = player.play();
    let _ = player.audio_events();
    let _ = player.audio_assets();
    let machines = player.state_machines().unwrap_or_default();
    for (machine, _) in &machines {
        for (_, name, kind, ..) in player.machine_inputs(machine).unwrap_or_default() {
            let _ = match kind {
                0 => player.set_bool(machine, &name, true),
                1 => player.set_trigger(machine, &name),
                _ => player.set_number(machine, &name, 0.7),
            };
        }
    }
    for (step, dt) in [0.0, 0.016, 0.3, 2.0, 10_000.0, 0.016].into_iter().enumerate() {
        let _ = player.advance(dt);
        let at = 60.0 * step as f64;
        let _ = player.pointer_moved(at, at);
        let _ = player.pointer_event(ListenerEventKind::PointerDown, at, at);
        let _ = player.pointer_event(ListenerEventKind::PointerUp, at, at);
        let _ = player.hit_test_document_point(at, at);
        let _ = player.document_point(300.0, 200.0, at, at);
        let _ = player.active_audio_clips();
        let _ = player.take_fired_audio_events();
        if let (Ok(document), Ok(frame)) = (player.document(), player.current_frame()) {
            let scene = build_render_scene(document, &frame);
            // Everything up to the GPU: outlines, dashes, masks and blurs.
            #[cfg(feature = "vello-render")]
            std::hint::black_box(kineto_engine::render::build_vello_scene_fitted(
                &scene,
                Some((300.0, 200.0)),
            ));
            std::hint::black_box(scene);
        }
    }
    true
}

/// Runs only as a child of the test below, over the seeds it is given.
#[test]
fn child() {
    let Ok(range) = std::env::var("KINETO_MUTATION_RANGE") else {
        return;
    };
    let (from, to) = range.split_once("..").unwrap();
    let (from, to): (u64, u64) = (from.parse().unwrap(), to.parse().unwrap());
    let seeds = seeds();
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            let mut played = 0;
            for seed in from..to {
                eprintln!("seed {seed}");
                let started = Instant::now();
                played += u32::from(exercise(mutate(&mut Random::new(seed), &seeds)));
                assert!(started.elapsed() < SLOWEST, "took {:?}", started.elapsed());
            }
            eprintln!("played {played}");
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn damaged_documents_are_refused_or_play() {
    let number = |name: &str, default: u64| {
        std::env::var(name).ok().map_or(default, |value| value.parse().unwrap())
    };
    let count = number("KINETO_MUTATIONS", 2_000);
    let first = number("KINETO_SEED", 1);
    let share = count.div_ceil(CHILDREN);

    let workers: Vec<_> = (0..CHILDREN)
        .map(|child| {
            let from = first + child * share;
            std::thread::spawn(move || run_child(from, from + share))
        })
        .collect();
    let results: Vec<_> = workers.into_iter().map(|worker| worker.join().unwrap()).collect();
    let failures: Vec<&String> = results.iter().filter_map(|r| r.as_ref().err()).collect();
    assert!(failures.is_empty(), "{failures:#?}");
    let played: u64 = results.iter().filter_map(|r| r.as_ref().ok()).sum();
    println!("{played} of {} damaged documents still played", share * CHILDREN);
    // Otherwise the edits are too rough to test anything past the loader.
    assert!(played * 4 > count, "only {played} documents loaded");
}

/// Runs seeds `from..to` in a process of their own; how many played, or the
/// last lines it printed.
fn run_child(from: u64, to: u64) -> Result<u64, String> {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child", "--nocapture"])
        .env("KINETO_MUTATION_RANGE", format!("{from}..{to}"))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let (lines, output) = mpsc::channel();
    let stderr = BufReader::new(child.stderr.take().unwrap());
    std::thread::spawn(move || {
        for line in stderr.lines().map_while(Result::ok) {
            if lines.send(line).is_err() {
                break;
            }
        }
    });
    let mut tail: Vec<String> = Vec::new();
    loop {
        match output.recv_timeout(SLOWEST * 2) {
            Ok(line) => {
                if let Some(played) = line.strip_prefix("played ") {
                    let _ = child.wait();
                    return Ok(played.parse().unwrap());
                }
                tail.push(line);
                if tail.len() > 8 {
                    tail.remove(0);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("hangs: {}", tail.join("\n")));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let status = child.wait().unwrap();
                return Err(format!("{status}: {}", tail.join("\n")));
            }
        }
    }
}
