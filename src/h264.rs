//! Hardware H.264 encoding through a Windows Media Foundation encoder transform.
use std::mem::ManuallyDrop;
use windows::core::{Interface, Result, GUID};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_MULTITHREADED};

pub struct Encoder {
    mft: IMFTransform,
    events: IMFMediaEventGenerator,
    wants_input: u32,
    time: i64,
    annex_b: bool,
}

unsafe fn media_type(subtype: GUID, width: u32, height: u32, bitrate: u32) -> Result<IMFMediaType> {
    let t = MFCreateMediaType()?;
    t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
    t.SetGUID(&MF_MT_SUBTYPE, &subtype)?;
    t.SetUINT64(&MF_MT_FRAME_SIZE, (u64::from(width) << 32) | u64::from(height))?;
    t.SetUINT64(&MF_MT_FRAME_RATE, (60u64 << 32) | 1)?;
    t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
    if bitrate > 0 {
        t.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
    }
    if subtype == MFVideoFormat_H264 {
        t.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Base.0 as u32)?;
    }
    Ok(t)
}

impl Encoder {
    pub fn new(width: u32, height: u32, bitrate: u32, codec: u8) -> Result<Self> {
        let format = match codec {
            2 => MFVideoFormat_HEVC,
            3 => MFVideoFormat_AV1,
            _ => MFVideoFormat_H264,
        };
        unsafe {
            // Already-initialised COM is fine, so the result is not checked.
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
            let out = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: format };
            let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
            let mut count = 0;
            MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER, None, Some(&out), &mut list, &mut count)?;
            let mut found = None;
            for i in 0..count as usize {
                if let Some(a) = std::ptr::read(list.add(i)) {
                    if found.is_none() {
                        found = a.ActivateObject::<IMFTransform>().ok();
                    }
                }
            }
            CoTaskMemFree(Some(list as *const _));
            let mft = found.ok_or_else(|| windows::core::Error::from(MF_E_TOPO_CODEC_NOT_FOUND))?;
            let attributes = mft.GetAttributes()?;
            attributes.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            attributes.SetUINT32(&MF_LOW_LATENCY, 1)?;
            mft.SetOutputType(0, &media_type(format, width, height, bitrate)?, 0)?;
            mft.SetInputType(0, &media_type(MFVideoFormat_NV12, width, height, 0)?, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            let events = mft.cast()?;
            Ok(Encoder { mft, events, wants_input: 0, time: 0, annex_b: codec != 3 })
        }
    }

    /// Encodes one NV12 frame. Returns Annex B data and whether it is a key frame.
    /// The data is empty if the encoder is holding the frame back.
    pub fn encode(&mut self, nv12: &[u8]) -> Result<(Vec<u8>, bool)> {
        unsafe {
            let mut fed = false;
            loop {
                if !fed && self.wants_input > 0 {
                    let buffer = MFCreateMemoryBuffer(nv12.len() as u32)?;
                    let mut p = std::ptr::null_mut();
                    buffer.Lock(&mut p, None, None)?;
                    std::ptr::copy_nonoverlapping(nv12.as_ptr(), p, nv12.len());
                    buffer.Unlock()?;
                    buffer.SetCurrentLength(nv12.len() as u32)?;
                    let sample = MFCreateSample()?;
                    sample.AddBuffer(&buffer)?;
                    sample.SetSampleTime(self.time)?;
                    sample.SetSampleDuration(166_666)?;
                    self.time += 166_666;
                    self.mft.ProcessInput(0, &sample, 0)?;
                    self.wants_input -= 1;
                    fed = true;
                }
                let kind = self.events.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0))?.GetType()?;
                if kind == METransformNeedInput.0 as u32 {
                    self.wants_input += 1;
                    if fed {
                        return Ok((Vec::new(), false));
                    }
                } else if kind == METransformHaveOutput.0 as u32 {
                    return self.output();
                }
            }
        }
    }

    unsafe fn output(&mut self) -> Result<(Vec<u8>, bool)> {
        let info = self.mft.GetOutputStreamInfo(0)?;
        let own = if info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0 {
            None
        } else {
            let sample = MFCreateSample()?;
            sample.AddBuffer(&MFCreateMemoryBuffer(info.cbSize)?)?;
            Some(sample)
        };
        let mut data = [MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: ManuallyDrop::new(own), dwStatus: 0, pEvents: ManuallyDrop::new(None) }];
        let mut status = 0;
        let result = self.mft.ProcessOutput(0, &mut data, &mut status);
        let sample = ManuallyDrop::take(&mut data[0].pSample);
        drop(ManuallyDrop::take(&mut data[0].pEvents));
        result?;
        let sample = sample.ok_or_else(|| windows::core::Error::from(MF_E_UNEXPECTED))?;
        let key = sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
        let buffer = sample.ConvertToContiguousBuffer()?;
        let (mut p, mut len) = (std::ptr::null_mut(), 0);
        buffer.Lock(&mut p, None, Some(&mut len))?;
        let mut bytes = std::slice::from_raw_parts(p, len as usize).to_vec();
        buffer.Unlock()?;
        // Some encoders give SPS/PPS only in the media type, the browser needs them in-band.
        if self.annex_b && key && !bytes.windows(4).take(64).any(|w| w[..3] == [0, 0, 1] && (w[3] & 0x1f == 7 || (w[3] >> 1) & 0x3f == 32)) {
            let t = self.mft.GetOutputCurrentType(0)?;
            let mut header = vec![0; t.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER).unwrap_or(0) as usize];
            if !header.is_empty() {
                t.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut header, None)?;
                header.extend_from_slice(&bytes);
                bytes = header;
            }
        }
        Ok((bytes, key))
    }
}
