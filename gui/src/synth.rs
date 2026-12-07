//! A tiny sine-wave synth so that clicking a key makes a sound.

use std::f32::consts::TAU;
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, Stream, StreamConfig};

const ATTACK_SECS: f32 = 0.005;
const LENGTH_SECS: f32 = 0.8;
const GAIN: f32 = 0.2;

struct Voice {
    phase: f32,
    /// Phase increment per sample (cycles).
    step: f32,
    /// Samples elapsed.
    age: u32,
}

pub struct Synth {
    // Kept alive for the lifetime of the synth; dropping it stops audio.
    _stream: Stream,
    voices: Arc<Mutex<Vec<Voice>>>,
    sample_rate: f32,
}

impl Synth {
    pub fn new() -> Result<Self, String> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or("no audio output device")?;
        let supported = device
            .default_output_config()
            .map_err(|e| format!("audio config: {}", e))?;
        let format = supported.sample_format();
        let config: StreamConfig = supported.into();
        let voices = Arc::new(Mutex::new(Vec::new()));

        let stream = match format {
            SampleFormat::F32 => build::<f32>(&device, &config, voices.clone()),
            SampleFormat::I16 => build::<i16>(&device, &config, voices.clone()),
            SampleFormat::U16 => build::<u16>(&device, &config, voices.clone()),
            SampleFormat::I32 => build::<i32>(&device, &config, voices.clone()),
            other => return Err(format!("unsupported sample format {:?}", other)),
        }?;
        stream.play().map_err(|e| format!("audio play: {}", e))?;

        Ok(Self {
            _stream: stream,
            voices,
            sample_rate: config.sample_rate.0 as f32,
        })
    }

    pub fn play(&self, note: u8) {
        let freq = 440.0 * 2f32.powf((f32::from(note) - 69.0) / 12.0);
        if let Ok(mut voices) = self.voices.lock() {
            voices.push(Voice {
                phase: 0.0,
                step: freq / self.sample_rate,
                age: 0,
            });
        }
    }
}

fn build<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    voices: Arc<Mutex<Vec<Voice>>>,
) -> Result<Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels);
    let sr = config.sample_rate.0 as f32;
    let attack = (ATTACK_SECS * sr) as u32;
    let length = (LENGTH_SECS * sr) as u32;

    device
        .build_output_stream(
            config,
            move |data: &mut [T], _| {
                let mut voices = match voices.lock() {
                    Ok(v) => v,
                    Err(_) => return,
                };
                for frame in data.chunks_mut(channels) {
                    let mut s = 0.0f32;
                    for v in voices.iter_mut() {
                        let env = if v.age < attack {
                            v.age as f32 / attack as f32
                        } else {
                            // Exponential decay to ~-60 dB over the voice length.
                            (-6.9 * (v.age - attack) as f32 / length as f32).exp()
                        };
                        s += (v.phase * TAU).sin() * env * GAIN;
                        v.phase = (v.phase + v.step).fract();
                        v.age += 1;
                    }
                    let out = T::from_sample(s.clamp(-1.0, 1.0));
                    for ch in frame.iter_mut() {
                        *ch = out;
                    }
                }
                voices.retain(|v| v.age < attack + length);
            },
            |e| eprintln!("audio stream error: {}", e),
            None,
        )
        .map_err(|e| format!("audio stream: {}", e))
}
