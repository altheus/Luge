//! One encoder per selected stream. Never reuse a partial frame across a seek.
use plx_media_codecs::ffi::{AVCodecParameters, AVPacket};
use std::ffi::c_void;
use plx_media_codecs::ffi::{avcodec, avutil};
use std::sync::atomic::Ordering;

#[repr(C)]
struct Api {
    av_frame_alloc: *mut c_void,
    av_frame_free: *mut c_void,
    av_frame_get_buffer: *mut c_void,
    av_frame_make_writable: *mut c_void,
    av_frame_unref: *mut c_void,
    av_packet_alloc: *mut c_void,
    av_packet_free: *mut c_void,
    av_packet_unref: *mut c_void,
    av_rescale_q: *mut c_void,
    avcodec_alloc_context3: *mut c_void,
    avcodec_find_decoder: *mut c_void,
    avcodec_find_encoder_by_name: *mut c_void,
    avcodec_free_context: *mut c_void,
    avcodec_open2: *mut c_void,
    avcodec_parameters_to_context: *mut c_void,
    avcodec_receive_frame: *mut c_void,
    avcodec_receive_packet: *mut c_void,
    avcodec_send_frame: *mut c_void,
    avcodec_send_packet: *mut c_void,
    max_decode_errors: u32,
}

fn resolved() -> Option<Box<Api>> {
    let get = |address: &std::sync::atomic::AtomicPtr<c_void>| {
        let ptr = address.load(Ordering::Acquire);
        (!ptr.is_null()).then_some(ptr)
    };
    Some(Box::new(Api {
        av_frame_alloc: get(&avutil::av_frame_alloc)?,
        av_frame_free: get(&avutil::av_frame_free)?,
        av_frame_get_buffer: get(&avutil::av_frame_get_buffer)?,
        av_frame_make_writable: get(&avutil::av_frame_make_writable)?,
        av_frame_unref: get(&avutil::av_frame_unref)?,
        av_packet_alloc: get(&avcodec::av_packet_alloc)?,
        av_packet_free: get(&avcodec::av_packet_free)?,
        av_packet_unref: get(&avcodec::av_packet_unref)?,
        av_rescale_q: get(&avutil::av_rescale_q)?,
        avcodec_alloc_context3: get(&avcodec::avcodec_alloc_context3)?,
        avcodec_find_decoder: get(&avcodec::avcodec_find_decoder)?,
        avcodec_find_encoder_by_name: get(&avcodec::avcodec_find_encoder_by_name)?,
        avcodec_free_context: get(&avcodec::avcodec_free_context)?,
        avcodec_open2: get(&avcodec::avcodec_open2)?,
        avcodec_parameters_to_context: get(&avcodec::avcodec_parameters_to_context)?,
        avcodec_receive_frame: get(&avcodec::avcodec_receive_frame)?,
        avcodec_receive_packet: get(&avcodec::avcodec_receive_packet)?,
        avcodec_send_frame: get(&avcodec::avcodec_send_frame)?,
        avcodec_send_packet: get(&avcodec::avcodec_send_packet)?,
        max_decode_errors: crate::ff_pcm::MAX_CONSECUTIVE_DECODE_ERRORS,
    }))
}


type Chunks = Vec<(i64, Vec<u8>)>;
type Emit = unsafe extern "C" fn(*mut c_void, *const u8, i32, i64) -> i32;
extern "C" {
    fn luge_surround_new(par: *const AVCodecParameters, api: *const Api) -> *mut c_void;
    fn luge_surround_free(state: *mut c_void);
    fn luge_surround_push(state: *mut c_void, packet: *const AVPacket, pts: i64, emit: Emit, chunks: *mut c_void) -> i32;
}

unsafe extern "C" fn emit(out: *mut c_void, data: *const u8, size: i32, pts: i64) -> i32 {
    let out = &mut *out.cast::<Chunks>();
    // At 640 kb/s one 32 ms frame is exactly 2560 bytes. Bound one
    // decoder packet's output even in a malformed input.
    if size != 2560 || data.is_null() || out.len() >= 128 { return 0 }
    out.push((pts, std::slice::from_raw_parts(data, size as usize).to_vec()));
    1
}

pub(crate) struct Encoder(*mut c_void, #[allow(dead_code)] Box<Api>);
impl Encoder {
    pub unsafe fn new(par: *const AVCodecParameters) -> Option<Self> {
        let api = resolved()?;
        let state = luge_surround_new(par, &*api);
        (!state.is_null()).then_some(Self(state, api))
    }

    pub unsafe fn push(&mut self, packet: *const AVPacket, pts: i64) -> Option<Chunks> {
        let mut chunks = Chunks::new();
        (luge_surround_push(self.0, packet, pts, emit, std::ptr::from_mut(&mut chunks).cast()) == 0).then_some(chunks)
    }
}
impl Drop for Encoder {
    fn drop(&mut self) { unsafe { luge_surround_free(self.0) } }
}

extern "C" {
    fn luge_surround_adts(rate: i32, api: *const Api) -> *mut c_void;
}

impl Encoder {
    fn adts(rate: i32) -> Option<Self> {
        let api = resolved()?;
        let state = unsafe { luge_surround_adts(rate, &*api) };
        (!state.is_null()).then_some(Self(state, api))
    }
}

/// One continuous decoder across fixed VOD segments. Only transform the
/// committed rendition. Prefetch and speculative ABR never advance this clock.
#[derive(Default)]
pub(crate) struct Vod {
    encoder: Option<Encoder>,
}

impl Vod {
    pub fn convert(&mut self, segment: &mut crate::ff::HlsSegmentOutput, last: bool) -> Option<()> {
        use crate::ff::HlsAu;
        let mut aus = Vec::with_capacity(segment.aus.len());
        let mut append = |chunks: Chunks, aus: &mut Vec<HlsAu>| {
            for (pts_ns, data) in chunks {
                aus.push(HlsAu { data, pts_ns, dur_ns: 32_000_000, key: 1, es: 2 });
                segment.audio_tail_ns = Some(pts_ns.saturating_add(32_000_000));
            }
        };
        for mut au in std::mem::take(&mut segment.aus) {
            if au.es != 2 { aus.push(au); continue }
            if self.encoder.is_none() { self.encoder = Some(Encoder::adts(segment.audio_rate_hz)?); }
            let mut packet: AVPacket = unsafe { std::mem::zeroed() };
            packet.size = au.data.len().try_into().ok()?;
            // AV_INPUT_BUFFER_PADDING_SIZE for the bit reader.
            au.data.resize(au.data.len().checked_add(64)?, 0);
            packet.data = au.data.as_mut_ptr();
            append(unsafe { self.encoder.as_mut()?.push(&packet, au.pts_ns)? }, &mut aus);
        }
        if last {
            if let Some(mut enc) = self.encoder.take() {
                append(unsafe { enc.push(std::ptr::null(), 0)? }, &mut aus);
            }
        }
        segment.aus = aus;
        segment.audio_rate_hz = 48_000;
        Some(())
    }
}
