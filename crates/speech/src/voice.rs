//! audio.cpp, which speaks text and finds where its words are in the audio. It comes as a library
//! that is downloaded with the first voice, so it is bound while running (C ABI `audiocpp.h`).

use std::collections::BTreeMap;
use std::ffi::{c_char, c_float, c_int, c_void, CStr, CString};
use std::path::Path;
use std::ptr::{null, null_mut};

use crate::wire::LoadVoice;

type Handle = *mut c_void;

#[repr(C)]
struct Backend {
    backend: *const c_char,
    device: c_int,
    threads: c_int,
}

macro_rules! bind {
    ($($name:ident: $symbol:literal ($($argument:ty),*) $(-> $result:ty)?;)*) => {
        struct Native { $($name: unsafe extern "C" fn($($argument),*) $(-> $result)?,)* }

        impl Native {
            fn open(path: &Path) -> Result<Native, libloading::Error> {
                // SAFETY: the library is the pinned audio.cpp build, whose functions have these
                // signatures; it is never closed.
                unsafe {
                    #[cfg(windows)]
                    let library: libloading::Library = libloading::os::windows::Library::load_with_flags(path, libloading::os::windows::LOAD_WITH_ALTERED_SEARCH_PATH)?.into();
                    #[cfg(not(windows))]
                    let library = libloading::Library::new(path)?;
                    let library = Box::leak(Box::new(library));
                    Ok(Native { $($name: *library.get(concat!("audiocpp_", $symbol).as_bytes())?,)* })
                }
            }
        }
    };
}

bind! {
    abi_version: "abi_version"() -> u32;
    last_error: "last_error"() -> *const c_char;
    registry_create: "registry_create"(*const c_char, *mut Handle) -> c_int;
    model_load: "model_load"(Handle, *const c_char, *const c_void, Handle, *mut Handle) -> c_int;
    model_free: "model_free"(Handle);
    model_supports: "model_supports"(Handle, *const c_char, *const c_char) -> c_int;
    model_language_count: "model_language_count"(Handle) -> usize;
    model_language: "model_language"(Handle, usize, *mut *const c_char) -> c_int;
    options_create: "options_create"() -> Handle;
    options_set: "options_set"(Handle, *const c_char, *const c_char) -> c_int;
    options_free: "options_free"(Handle);
    session_create: "session_create"(Handle, *const c_char, *const c_char, *const Backend, Handle, *mut Handle) -> c_int;
    session_free: "session_free"(Handle);
    session_run: "session_run"(Handle, Handle, *mut Handle) -> c_int;
    stream_start: "stream_start"(Handle, Handle) -> c_int;
    stream_next_event: "stream_next_event"(Handle, *mut Handle) -> c_int;
    stream_set_event_callback: "stream_set_event_callback"(Handle, Option<unsafe extern "C" fn(Handle, *mut c_void)>, *mut c_void) -> c_int;
    stream_finish: "stream_finish"(Handle, *mut Handle) -> c_int;
    stream_reset: "stream_reset"(Handle) -> c_int;
    event_as_result: "event_as_result"(Handle) -> Handle;
    event_free: "event_free"(Handle);
    request_create: "request_create"() -> Handle;
    request_free: "request_free"(Handle);
    request_set_text: "request_set_text"(Handle, *const c_char, *const c_char) -> c_int;
    request_set_option: "request_set_option"(Handle, *const c_char, *const c_char) -> c_int;
    request_set_audio: "request_set_audio"(Handle, *const c_float, usize, c_int, c_int) -> c_int;
    request_set_voice_audio: "request_set_voice_audio"(Handle, *const c_float, usize, c_int, c_int) -> c_int;
    result_free: "result_free"(Handle);
    result_audio: "result_audio"(Handle, *mut *const c_float, *mut usize, *mut c_int, *mut c_int) -> c_int;
    named_audio_count: "result_named_audio_count"(Handle) -> usize;
    named_audio: "result_named_audio"(Handle, usize, *mut *const c_char, *mut *const c_float, *mut usize, *mut c_int, *mut c_int) -> c_int;
    word_count: "result_word_count"(Handle) -> usize;
    word: "result_word"(Handle, usize, *mut *const c_char, *mut i64, *mut i64, *mut c_float) -> c_int;
}

/// Interleaved samples in -1..1.
pub struct Sound {
    pub samples: Vec<f32>,
    pub rate: u32,
    pub channels: usize,
}

/// A word with the samples it lasts.
pub struct Timed {
    pub word: String,
    pub start: i64,
    pub end: i64,
}

fn text(pointer: *const c_char) -> String {
    if pointer.is_null() {
        return String::new();
    }
    // SAFETY: the library returns strings that end in a zero and live until its next call.
    unsafe { CStr::from_ptr(pointer) }.to_string_lossy().into_owned()
}

fn c(value: &str) -> CString {
    CString::new(value.replace('\0', " ")).unwrap_or_default()
}

impl Native {
    fn check(&self, status: c_int, doing: &str) -> Result<(), String> {
        if status == 0 {
            return Ok(());
        }
        // SAFETY: takes nothing.
        Err(format!("audio.cpp {doing} failed ({status}): {}", text(unsafe { (self.last_error)() })))
    }
}

/// A request or a result, freed with what made it.
struct Owned<'a>(Handle, &'a unsafe extern "C" fn(Handle));

impl Drop for Owned<'_> {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: owned here and freed once.
            unsafe { (self.1)(self.0) }
        }
    }
}

/// Ends a stream, heard to its end or not, so that the next can start.
struct Reset<'a>(&'a Voice);

impl Drop for Reset<'_> {
    fn drop(&mut self) {
        // SAFETY: the session outlives the stream.
        unsafe {
            (self.0.native.stream_reset)(self.0.session);
            (self.0.native.stream_set_event_callback)(self.0.session, None, null_mut());
        }
    }
}

struct Pushed<'a> {
    voice: &'a Voice,
    heard: &'a mut dyn FnMut(Sound) -> bool,
    going: bool,
    any: bool,
}

/// Takes the audio of a stream's event.
unsafe extern "C" fn on_event(event: Handle, listener: *mut c_void) {
    // SAFETY: the listener is the `Pushed` of the one stream that is running, on this thread.
    let pushed = unsafe { &mut *listener.cast::<Pushed>() };
    // SAFETY: the event lives until this returns.
    let Ok(sound) = pushed.voice.audio(unsafe { (pushed.voice.native.event_as_result)(event) }) else { return };
    if pushed.going && !sound.samples.is_empty() {
        pushed.any = true;
        pushed.going = (pushed.heard)(sound);
    }
}

/// A model with the one session it speaks or listens in.
pub struct Voice {
    native: Native,
    model: Handle,
    session: Handle,
    streaming: bool,
    pub backend: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Task {
    Speak,
    Align,
}

impl Voice {
    /// On `backend`, which stands in for the one of `from`.
    pub fn load(from: &LoadVoice, task: Task, backend: &str) -> Result<Voice, String> {
        let native = Native::open(&from.library).map_err(|error| error.to_string())?;
        // SAFETY: the signatures are those of this major version, which is checked first.
        unsafe {
            if (native.abi_version)() >> 16 != 0 {
                return Err("Unsupported audio.cpp version.".into());
            }
            let mut registry = null_mut();
            native.check((native.registry_create)(null(), &mut registry), "registry creation")?;
            let mut loaded = null_mut();
            let path = c(from.path.to_str().ok_or("The model's path is not text.")?);
            native.check((native.model_load)(registry, path.as_ptr(), null(), null_mut(), &mut loaded), "model load")?;
            let mut voice = Voice { native, model: loaded, session: null_mut(), streaming: false, backend: "cpu" };
            let name = if task == Task::Speak { c"tts" } else { c"align" };
            let supports = |mode: &CStr| (voice.native.model_supports)(loaded, name.as_ptr(), mode.as_ptr()) == 1;
            voice.streaming = task == Task::Speak && supports(c"streaming");
            if !voice.streaming && !supports(c"offline") {
                return Err("The model cannot do this.".into());
            }
            let mode = if voice.streaming { c"streaming" } else { c"offline" };
            let options = Owned((voice.native.options_create)(), &voice.native.options_free);
            for (key, value) in &from.options {
                voice.native.check((voice.native.options_set)(options.0, c(key).as_ptr(), c(value).as_ptr()), key)?;
            }
            let open = |backend: &str| {
                let (backend, mut session) = (c(backend), null_mut());
                let config = Backend { backend: backend.as_ptr(), device: 0, threads: from.threads as c_int };
                let status = (voice.native.session_create)(loaded, name.as_ptr(), mode.as_ptr(), &config, options.0, &mut session);
                voice.native.check(status, "session creation").map(|()| session)
            };
            let preferred = ["metal", "vulkan"].into_iter().find(|known| *known == backend);
            let (backend, session) = match preferred.map(|backend| (backend, open(backend))) {
                Some((backend, Ok(session))) => (backend, session),
                _ => ("cpu", open("cpu")?),
            };
            drop(options);
            (voice.backend, voice.session) = (backend, session);
            Ok(voice)
        }
    }

    /// As the model spells them.
    pub fn languages(&self) -> Vec<String> {
        // SAFETY: the strings belong to the model and are copied.
        unsafe {
            (0..(self.native.model_language_count)(self.model))
                .filter_map(|index| {
                    let mut language = null();
                    ((self.native.model_language)(self.model, index, &mut language) == 0).then(|| text(language))
                })
                .collect()
        }
    }

    fn request(&self, words: &str, language: Option<&str>, options: &BTreeMap<String, String>) -> Result<Owned<'_>, String> {
        let (words, language) = (c(words), language.map(c));
        // SAFETY: the request copies everything it is given.
        unsafe {
            let request = Owned((self.native.request_create)(), &self.native.request_free);
            if request.0.is_null() {
                return Err("audio.cpp could not make a request.".into());
            }
            let language = language.as_ref().map_or(null(), |language| language.as_ptr());
            self.native.check((self.native.request_set_text)(request.0, words.as_ptr(), language), "text")?;
            for (key, value) in options {
                self.native.check((self.native.request_set_option)(request.0, c(key).as_ptr(), c(value).as_ptr()), key)?;
            }
            Ok(request)
        }
    }

    /// Families that speak in parts name each one; those that speak all at once do not.
    fn audio(&self, result: Handle) -> Result<Sound, String> {
        let (mut samples, mut frames, mut rate, mut channels, mut name) = (null(), 0, 0, 0, null());
        // SAFETY: the samples belong to the result and are copied before it is freed.
        unsafe {
            let status = if (self.native.named_audio_count)(result) > 0 {
                (self.native.named_audio)(result, 0, &mut name, &mut samples, &mut frames, &mut rate, &mut channels)
            } else {
                (self.native.result_audio)(result, &mut samples, &mut frames, &mut rate, &mut channels)
            };
            self.native.check(status, "audio")?;
            let length = frames * channels.max(0) as usize;
            let samples = if length == 0 { Vec::new() } else { std::slice::from_raw_parts(samples, length).to_vec() };
            Ok(Sound { samples, rate: rate as u32, channels: channels.max(1) as usize })
        }
    }

    /// Speaks the text, handing over each part as it is ready until `heard` says to stop.
    pub fn speak(
        &self,
        words: &str,
        language: Option<&str>,
        options: &BTreeMap<String, String>,
        clip: Option<&Sound>,
        heard: &mut dyn FnMut(Sound) -> bool,
    ) -> Result<(), String> {
        let request = self.request(words, language, options)?;
        // SAFETY: the session and the handles made here are used by this thread alone.
        unsafe {
            if let Some(clip) = clip {
                let status = (self.native.request_set_voice_audio)(request.0, clip.samples.as_ptr(), clip.samples.len() / clip.channels, clip.rate as c_int, clip.channels as c_int);
                self.native.check(status, "voice")?;
            }
            if !self.streaming {
                let mut result = Owned(null_mut(), &self.native.result_free);
                self.native.check((self.native.session_run)(self.session, request.0, &mut result.0), "speaking")?;
                heard(self.audio(result.0)?);
                return Ok(());
            }
            let mut pushed = Pushed { voice: self, heard, going: true, any: false };
            let listener = (&raw mut pushed).cast();
            self.native.check((self.native.stream_set_event_callback)(self.session, Some(on_event), listener), "stream")?;
            let _reset = Reset(self);
            self.native.check((self.native.stream_start)(self.session, request.0), "stream start")?;
            drop(request);
            // A model hands over its parts when asked, or calls with them while it starts or
            // finishes, or has one result at the end.
            loop {
                let mut event = Owned(null_mut(), &self.native.event_free);
                self.native.check((self.native.stream_next_event)(self.session, &mut event.0), "speaking")?;
                if event.0.is_null() {
                    break;
                }
                on_event(event.0, listener);
                if !(*listener.cast::<Pushed>()).going {
                    return Ok(());
                }
            }
            let mut result = Owned(null_mut(), &self.native.result_free);
            self.native.check((self.native.stream_finish)(self.session, &mut result.0), "speaking")?;
            let pushed = &mut *listener.cast::<Pushed>();
            if !pushed.any && !result.0.is_null() {
                (pushed.heard)(self.audio(result.0)?);
            }
            Ok(())
        }
    }

    pub fn align(&self, pcm: &[f32], rate: u32, words: &str, language: &str, options: &BTreeMap<String, String>) -> Result<Vec<Timed>, String> {
        let request = self.request(words, Some(language), options)?;
        // SAFETY: as in `speak`.
        unsafe {
            self.native.check((self.native.request_set_audio)(request.0, pcm.as_ptr(), pcm.len(), rate as c_int, 1), "audio")?;
            let mut result = Owned(null_mut(), &self.native.result_free);
            self.native.check((self.native.session_run)(self.session, request.0, &mut result.0), "alignment")?;
            (0..(self.native.word_count)(result.0))
                .map(|index| {
                    let (mut word, mut start, mut end, mut sure) = (null(), 0, 0, 0.0);
                    self.native.check((self.native.word)(result.0, index, &mut word, &mut start, &mut end, &mut sure), "word")?;
                    Ok(Timed { word: text(word), start, end })
                })
                .collect()
        }
    }
}

impl Drop for Voice {
    fn drop(&mut self) {
        // SAFETY: both are owned; freeing null does nothing.
        unsafe {
            (self.native.session_free)(self.session);
            (self.native.model_free)(self.model);
        }
    }
}
