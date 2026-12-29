use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::audio::{AudioBackend, AudioController, PlaybackOutcome, UnavailableBackend};
use crate::error::AudioError;
use crate::sounds::{DEFAULT_SOUNDS_DIR, SoundCatalog, SoundEvent};

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "chess-audio-{label}-{}-{nanos}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn write_sound_file(&self, event: SoundEvent) {
        fs::write(self.path.join(event.file_name()), b"RIFF....WAVE").expect("write dummy asset");
    }

    fn write_all_sound_files(&self) {
        for event in SoundEvent::ALL {
            self.write_sound_file(event);
        }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[derive(Clone, Debug, PartialEq)]
struct PlayCall {
    event: SoundEvent,
    asset: PathBuf,
    volume: f32,
}

#[derive(Debug)]
struct RecordingState {
    available: bool,
    fail_plays: bool,
    calls: Vec<PlayCall>,
}

impl Default for RecordingState {
    fn default() -> Self {
        Self {
            available: true,
            fail_plays: false,
            calls: Vec::new(),
        }
    }
}

#[derive(Clone, Default)]
struct RecordingBackend {
    state: Arc<Mutex<RecordingState>>,
}

impl RecordingBackend {
    fn new() -> Self {
        Self::default()
    }

    fn unavailable() -> Self {
        let backend = Self::default();
        backend.state.lock().expect("lock").available = false;
        backend
    }

    fn set_available(&self, available: bool) {
        self.state.lock().expect("lock").available = available;
    }

    fn set_fail_plays(&self, fail: bool) {
        self.state.lock().expect("lock").fail_plays = fail;
    }

    fn calls(&self) -> Vec<PlayCall> {
        self.state.lock().expect("lock").calls.clone()
    }
}

impl AudioBackend for RecordingBackend {
    fn is_available(&mut self) -> bool {
        self.state.lock().expect("lock").available
    }

    fn play(&mut self, event: SoundEvent, asset: &Path, volume: f32) -> Result<(), AudioError> {
        let mut state = self.state.lock().expect("lock");
        state.calls.push(PlayCall {
            event,
            asset: asset.to_path_buf(),
            volume,
        });
        if state.fail_plays {
            Err(AudioError::PlaybackFailed(
                "simulated backend failure".to_owned(),
            ))
        } else {
            Ok(())
        }
    }
}

#[test]
fn sound_event_catalog_is_complete_and_convertible() {
    assert_eq!(SoundEvent::ALL.len(), 6);

    let mut keys = Vec::new();
    let mut files = Vec::new();
    for event in SoundEvent::ALL {
        let key = event.key();
        let file = event.file_name();

        assert!(!key.is_empty());
        assert!(file.ends_with(".wav"), "unexpected file name '{file}'");
        assert_eq!(event.to_string(), key);
        assert_eq!(SoundEvent::from_key(key), Some(event));
        assert_eq!(key.parse::<SoundEvent>().expect("parse key"), event);

        keys.push(key);
        files.push(file);
    }

    keys.sort_unstable();
    keys.dedup();
    assert_eq!(
        keys.len(),
        SoundEvent::ALL.len(),
        "event keys must be unique"
    );

    files.sort_unstable();
    files.dedup();
    assert_eq!(
        files.len(),
        SoundEvent::ALL.len(),
        "asset file names must be unique"
    );

    assert_eq!(SoundEvent::from_key("unknown"), None);
    assert!(matches!(
        "pause".parse::<SoundEvent>(),
        Err(AudioError::UnknownEvent(_))
    ));
}

#[test]
fn catalog_resolves_assets_and_reports_missing_files() {
    let default_catalog = SoundCatalog::default();
    assert_eq!(default_catalog.root(), Path::new(DEFAULT_SOUNDS_DIR));
    assert_eq!(
        default_catalog.path_for(SoundEvent::Check),
        Path::new(DEFAULT_SOUNDS_DIR).join("check.wav")
    );

    let dir = TempDir::new("catalog");
    let catalog = SoundCatalog::new(dir.path());
    assert_eq!(catalog.root(), dir.path());
    assert_eq!(catalog.missing_events(), SoundEvent::ALL.to_vec());
    assert!(catalog.resolve(SoundEvent::Move).is_none());

    dir.write_sound_file(SoundEvent::Move);
    dir.write_sound_file(SoundEvent::GameOver);

    assert!(catalog.exists(SoundEvent::Move));
    assert!(catalog.exists(SoundEvent::GameOver));
    assert!(!catalog.exists(SoundEvent::Capture));

    let asset = catalog
        .resolve(SoundEvent::Move)
        .expect("move asset exists");
    assert_eq!(asset.event(), SoundEvent::Move);
    assert_eq!(asset.file_name(), "move.wav");
    assert_eq!(asset.path(), dir.path().join("move.wav"));
    assert!(asset.exists());

    assert_eq!(
        catalog.missing_events(),
        vec![
            SoundEvent::Capture,
            SoundEvent::Check,
            SoundEvent::Castling,
            SoundEvent::Error,
        ]
    );
}

#[test]
fn plays_events_when_unmuted_and_available() {
    let dir = TempDir::new("play");
    dir.write_all_sound_files();
    let catalog = SoundCatalog::new(dir.path());

    let backend = RecordingBackend::new();
    let mut controller = AudioController::new(catalog, Box::new(backend.clone()));

    assert!(!controller.is_muted());
    assert!(!controller.fallback_active());
    assert!(!controller.is_silent());
    assert_eq!(controller.volume(), 1.0);
    assert_eq!(controller.catalog(), &SoundCatalog::new(dir.path()));

    assert_eq!(controller.play(SoundEvent::Move), PlaybackOutcome::Played);
    assert_eq!(
        controller.play(SoundEvent::Capture),
        PlaybackOutcome::Played
    );

    controller.set_volume(0.5);
    assert_eq!(controller.volume(), 0.5);
    assert_eq!(controller.play(SoundEvent::Check), PlaybackOutcome::Played);

    let calls = backend.calls();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0].event, SoundEvent::Move);
    assert_eq!(calls[0].asset, dir.path().join("move.wav"));
    assert_eq!(calls[0].volume, 1.0);
    assert_eq!(calls[1].event, SoundEvent::Capture);
    assert_eq!(calls[1].asset, dir.path().join("capture.wav"));
    assert_eq!(calls[2].event, SoundEvent::Check);
    assert_eq!(calls[2].asset, dir.path().join("check.wav"));
    assert_eq!(calls[2].volume, 0.5);
}

#[test]
fn mute_blocks_playback_until_unmuted() {
    let dir = TempDir::new("mute");
    dir.write_all_sound_files();
    let catalog = SoundCatalog::new(dir.path());

    let backend = RecordingBackend::new();
    let mut controller = AudioController::new(catalog, Box::new(backend.clone()));

    controller.set_muted(true);
    assert!(controller.is_muted());
    assert!(controller.is_silent());
    assert_eq!(controller.play(SoundEvent::Move), PlaybackOutcome::Muted);
    assert!(backend.calls().is_empty());

    assert!(!controller.toggle_muted());
    assert!(!controller.is_muted());
    assert_eq!(controller.play(SoundEvent::Move), PlaybackOutcome::Played);
    assert_eq!(backend.calls().len(), 1);

    controller.set_muted(true);
    controller.set_volume(0.3);
    assert_eq!(
        controller.play(SoundEvent::Castling),
        PlaybackOutcome::Muted
    );
    assert_eq!(backend.calls().len(), 1);

    assert!(!controller.toggle_muted());
    assert_eq!(
        controller.play(SoundEvent::Castling),
        PlaybackOutcome::Played
    );
    assert_eq!(backend.calls().len(), 2);
    assert_eq!(backend.calls()[1].volume, 0.3);
}

#[test]
fn zero_volume_is_silent_and_volume_is_clamped() {
    let dir = TempDir::new("volume");
    dir.write_all_sound_files();
    let catalog = SoundCatalog::new(dir.path());

    let backend = RecordingBackend::new();
    let mut controller = AudioController::new(catalog, Box::new(backend.clone()));

    controller.set_volume(2.5);
    assert_eq!(controller.volume(), 1.0);
    controller.set_volume(-1.0);
    assert_eq!(controller.volume(), 0.0);
    assert!(controller.is_silent());
    assert_eq!(controller.play(SoundEvent::Move), PlaybackOutcome::Muted);
    assert!(backend.calls().is_empty());

    controller.set_volume(f32::NAN);
    assert_eq!(controller.volume(), 0.0);
    controller.set_volume(f32::INFINITY);
    assert_eq!(controller.volume(), 0.0);

    controller.set_volume(1.0);
    assert!(!controller.is_silent());
    assert_eq!(controller.play(SoundEvent::Move), PlaybackOutcome::Played);
    assert_eq!(backend.calls().len(), 1);
}

#[test]
fn missing_assets_are_skipped_without_panic() {
    let dir = TempDir::new("missing");
    let catalog = SoundCatalog::new(dir.path());

    let backend = RecordingBackend::new();
    let mut controller = AudioController::new(catalog, Box::new(backend.clone()));

    for event in SoundEvent::ALL {
        assert_eq!(controller.play(event), PlaybackOutcome::MissingAsset);
    }
    assert!(backend.calls().is_empty());
    assert!(!controller.fallback_active());
    assert_eq!(
        controller.catalog().missing_events(),
        SoundEvent::ALL.to_vec()
    );

    // A missing asset is not fatal: once a file appears, playback works.
    dir.write_sound_file(SoundEvent::Move);
    assert_eq!(controller.play(SoundEvent::Move), PlaybackOutcome::Played);
    assert_eq!(
        controller.play(SoundEvent::Capture),
        PlaybackOutcome::MissingAsset
    );
    assert_eq!(backend.calls().len(), 1);

    // A catalog root that does not exist at all is handled the same way.
    let absent = TempDir::new("absent");
    let missing_root = absent.path().join("does-not-exist");
    let missing_backend = RecordingBackend::new();
    let mut missing = AudioController::new(
        SoundCatalog::new(&missing_root),
        Box::new(missing_backend.clone()),
    );
    assert_eq!(
        missing.play(SoundEvent::Error),
        PlaybackOutcome::MissingAsset
    );
    assert!(missing_backend.calls().is_empty());
    assert!(!missing.fallback_active());
}

#[test]
fn unavailable_device_falls_back_to_silence() {
    let dir = TempDir::new("unavailable");
    dir.write_all_sound_files();
    let catalog = SoundCatalog::new(dir.path());

    // Backend that is unavailable from the start.
    let backend = RecordingBackend::unavailable();
    let mut controller = AudioController::new(catalog.clone(), Box::new(backend.clone()));
    assert!(controller.fallback_active());
    assert!(controller.is_silent());
    assert!(!controller.is_muted());
    assert_eq!(
        controller.play(SoundEvent::Move),
        PlaybackOutcome::Unavailable
    );
    assert_eq!(
        controller.play(SoundEvent::Capture),
        PlaybackOutcome::Unavailable
    );
    assert!(backend.calls().is_empty());
    assert!(!controller.refresh_output());

    // Device becomes available later.
    backend.set_available(true);
    assert!(controller.refresh_output());
    assert!(!controller.fallback_active());
    assert_eq!(controller.play(SoundEvent::Move), PlaybackOutcome::Played);
    assert_eq!(backend.calls().len(), 1);

    // UnavailableBackend and AudioController::silent are always safe.
    let mut direct = AudioController::new(catalog.clone(), Box::new(UnavailableBackend));
    assert!(direct.fallback_active());
    assert_eq!(
        direct.play(SoundEvent::GameOver),
        PlaybackOutcome::Unavailable
    );

    let mut silent = AudioController::silent(catalog);
    assert!(silent.fallback_active());
    assert!(silent.is_silent());
    for event in SoundEvent::ALL {
        assert_eq!(silent.play(event), PlaybackOutcome::Unavailable);
    }
    assert!(!silent.refresh_output());
    assert_eq!(silent.play(SoundEvent::Move), PlaybackOutcome::Unavailable);
}

#[test]
fn backend_failure_engages_fallback_and_can_recover() {
    let dir = TempDir::new("failure");
    dir.write_all_sound_files();
    let catalog = SoundCatalog::new(dir.path());

    let backend = RecordingBackend::new();
    backend.set_fail_plays(true);
    let mut controller = AudioController::new(catalog, Box::new(backend.clone()));

    assert_eq!(
        controller.play(SoundEvent::Move),
        PlaybackOutcome::Unavailable
    );
    assert!(controller.fallback_active());
    assert_eq!(backend.calls().len(), 1);

    // While in fallback, the backend is not called again.
    assert_eq!(
        controller.play(SoundEvent::Capture),
        PlaybackOutcome::Unavailable
    );
    assert_eq!(backend.calls().len(), 1);

    // Explicit mute takes precedence over the fallback state.
    controller.set_muted(true);
    assert_eq!(controller.play(SoundEvent::Move), PlaybackOutcome::Muted);
    controller.set_muted(false);

    // Once the backend recovers, refresh_output restores playback.
    backend.set_fail_plays(false);
    assert!(controller.refresh_output());
    assert!(!controller.fallback_active());
    assert_eq!(
        controller.play(SoundEvent::Capture),
        PlaybackOutcome::Played
    );
    assert_eq!(backend.calls().len(), 2);
}
