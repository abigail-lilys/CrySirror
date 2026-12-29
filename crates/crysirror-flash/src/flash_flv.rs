// SPDX-License-Identifier: MPL-2.0
//! Scoped companion media for the existing Ruffle worker. Ruffle owns the
//! NetStream timeline and audio; the shared Spark decoder produces pictures.
use super::*;
use crysirror_video::flv::SparkDecoder;
use ruffle_render::{
    backend::RenderBackend,
    bitmap::{Bitmap, BitmapFormat, BitmapInfo, PixelRegion},
};
use ruffle_video::{
    VideoStreamHandle,
    backend::VideoBackend,
    error::Error as VideoError,
    frame::{EncodedFrame, FrameDependency},
};
use slotmap::SlotMap;
use std::{
    borrow::Cow,
    cell::RefCell,
    collections::VecDeque,
    rc::Rc,
    task::{Context as TaskContext, Poll, Waker},
};

pub(super) const MAX_COMPANION_BYTES: u64 = 32 << 20;
const CHUNK: usize = 64 * 1024;
const MAX_FUTURES: usize = 4;
const MAX_FETCHES: usize = 4;
const MAX_STREAMS: usize = 4;

pub(super) type Futures = Rc<RefCell<VecDeque<OwnedFuture<(), loader::Error>>>>;

pub(super) struct Companion {
    url: Url,
    bytes: Arc<[u8]>,
    requests: std::cell::Cell<usize>,
    pub(super) futures: Futures,
}

impl Companion {
    pub(super) fn new(url: Url, bytes: Vec<u8>) -> Self {
        Self {
            url,
            bytes: bytes.into(),
            requests: 0.into(),
            futures: Default::default(),
        }
    }

    pub(super) fn fetch(&self, request: &NavRequest) -> Option<Box<dyn SuccessResponse>> {
        // An exact URL match, not a general directory, URL, or file capability.
        if request.method() != NavigationMethod::Get
            || request.body().is_some()
            || Url::parse(request.url()).ok().as_ref() != Some(&self.url)
            || self.requests.get() >= MAX_FETCHES
        {
            return None;
        }
        self.requests.set(self.requests.get() + 1);
        Some(Box::new(Response {
            url: self.url.to_string(),
            bytes: self.bytes.clone(),
            at: 0,
        }))
    }

    pub(super) fn spawn(&self, future: OwnedFuture<(), loader::Error>) {
        let mut futures = self.futures.borrow_mut();
        if futures.len() < MAX_FUTURES {
            futures.push_back(future);
        }
    }
}

struct Response {
    url: String,
    bytes: Arc<[u8]>,
    at: usize,
}
impl SuccessResponse for Response {
    fn url(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.url)
    }
    fn set_url(&mut self, url: String) {
        self.url = url;
    }
    fn body(self: Box<Self>) -> OwnedFuture<Vec<u8>, loader::Error> {
        Box::pin(async move { Ok(self.bytes.to_vec()) })
    }
    fn text_encoding(&self) -> Option<&'static encoding_rs::Encoding> {
        None
    }
    fn status(&self) -> u16 {
        200
    }
    fn redirected(&self) -> bool {
        false
    }
    fn expected_length(&self) -> Result<Option<u64>, loader::Error> {
        Ok(Some(self.bytes.len() as u64))
    }
    fn next_chunk(&mut self) -> OwnedFuture<Option<Vec<u8>>, loader::Error> {
        if self.at == self.bytes.len() {
            return async_return(Ok(None));
        }
        let start = self.at;
        self.at = (self.at + CHUNK).min(self.bytes.len());
        let end = self.at;
        let bytes = self.bytes.clone();
        // Yield once per chunk: one poll cannot submit an entire video and
        // monopolize the worker. This executor polls again at the next tick.
        let mut yielded = false;
        Box::pin(std::future::poll_fn(move |_| {
            if !yielded {
                yielded = true;
                return Poll::Pending;
            }
            Poll::Ready(Ok(Some(bytes[start..end].to_vec())))
        }))
    }
}

pub(super) fn poll_futures(futures: &Futures) -> Result<()> {
    let count = futures.borrow().len();
    let mut cx = TaskContext::from_waker(Waker::noop());
    for _ in 0..count {
        let mut future = futures.borrow_mut().pop_front().expect("counted queue");
        match future.as_mut().poll(&mut cx) {
            Poll::Pending => futures.borrow_mut().push_back(future),
            Poll::Ready(Ok(())) => {}
            Poll::Ready(Err(err)) => bail!("Flash companion loader: {err}"),
        }
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct SharedVideo(SlotMap<VideoStreamHandle, Stream>);
#[derive(Default)]
struct Stream {
    codec: SparkDecoder,
    bitmap: Option<BitmapInfo>,
}

fn decoder_error(err: anyhow::Error) -> VideoError {
    VideoError::DecoderError(err.into_boxed_dyn_error())
}

impl VideoBackend for SharedVideo {
    fn register_video_stream(
        &mut self,
        _: u32,
        _: (u16, u16),
        codec: ruffle_core::swf::VideoCodec,
        _: ruffle_core::swf::VideoDeblocking,
    ) -> Result<VideoStreamHandle, VideoError> {
        if codec != ruffle_core::swf::VideoCodec::H263 {
            return Err(VideoError::UnsupportedCodec(codec));
        }
        if self.0.len() == MAX_STREAMS {
            return Err(VideoError::DecodingNotSupported);
        }
        Ok(self.0.insert(Stream::default()))
    }
    fn configure_video_stream_decoder(
        &mut self,
        handle: VideoStreamHandle,
        bytes: &[u8],
    ) -> Result<(), VideoError> {
        if !self.0.contains_key(handle) {
            return Err(VideoError::VideoStreamIsNotRegistered);
        }
        if !bytes.is_empty() {
            return Err(VideoError::DecodingNotSupported);
        }
        Ok(())
    }
    fn preload_video_stream_frame(
        &mut self,
        handle: VideoStreamHandle,
        packet: EncodedFrame<'_>,
    ) -> Result<FrameDependency, VideoError> {
        if packet.codec != ruffle_core::swf::VideoCodec::H263 {
            return Err(VideoError::UnsupportedCodec(packet.codec));
        }
        let stream = self
            .0
            .get(handle)
            .ok_or(VideoError::VideoStreamIsNotRegistered)?;
        let (_, key) = stream.codec.inspect(packet.data).map_err(decoder_error)?;
        Ok(if key {
            FrameDependency::None
        } else {
            FrameDependency::Past
        })
    }
    fn decode_video_stream_frame(
        &mut self,
        handle: VideoStreamHandle,
        packet: EncodedFrame<'_>,
        renderer: &mut dyn RenderBackend,
    ) -> Result<BitmapInfo, VideoError> {
        if packet.codec != ruffle_core::swf::VideoCodec::H263 {
            return Err(VideoError::UnsupportedCodec(packet.codec));
        }
        let stream = self
            .0
            .get_mut(handle)
            .ok_or(VideoError::VideoStreamIsNotRegistered)?;
        let size = stream
            .bitmap
            .as_ref()
            .map(|image| [image.width, image.height]);
        let pic = stream
            .codec
            .decode(packet.data, size)
            .map_err(decoder_error)?;
        let frame = Bitmap::new(pic.width, pic.height, BitmapFormat::Rgba, pic.rgba);
        if let Some(image) = &stream.bitmap {
            renderer.update_texture(
                &image.handle,
                frame,
                PixelRegion::for_whole_size(pic.width, pic.height),
            )?;
            return Ok(image.clone());
        }
        let bitmap = BitmapInfo {
            handle: renderer.register_bitmap(frame)?,
            width: pic.width,
            height: pic.height,
        };
        stream.bitmap = Some(bitmap.clone());
        Ok(bitmap)
    }
}
