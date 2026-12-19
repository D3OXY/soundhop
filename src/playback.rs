use crate::wire::{FRAMES, MIC_HISTORY, Samples, Token};
use crossbeam_channel::Receiver;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(crate) struct Packet {
    pub session: Token,
    pub seq: u64,
    pub rate: u32,
    pub samples: Box<Samples>,
}

const STEREO_TARGET: u32 = 24;
const MIC_TARGET: u32 = 50;
pub struct Player {
    input: Receiver<Packet>,
    rendered: Arc<AtomicBool>,
    slots: Vec<Option<Packet>>,
    microphone: bool,
    session: Token,
    rate: u32,
    next: u64,
    newest: u64,
    offset: f64,
    running: bool,
    target_ms: u32,
    stable: u32,
}

impl Player {
    #[cfg(any(windows, test))]
    pub(crate) fn new(input: Receiver<Packet>, rendered: Arc<AtomicBool>) -> Self {
        Self::with_mode(input, rendered, false)
    }

    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn microphone(input: Receiver<Packet>) -> Self {
        Self::with_mode(input, Arc::default(), true)
    }

    fn with_mode(input: Receiver<Packet>, rendered: Arc<AtomicBool>, microphone: bool) -> Self {
        let capacity = if microphone { MIC_HISTORY * 2 } else { 128 };
        Self {
            input,
            rendered,
            slots: std::iter::repeat_with(|| None).take(capacity).collect(),
            microphone,
            session: [0; 16],
            rate: 0,
            next: 0,
            newest: 0,
            offset: 0.,
            running: false,
            target_ms: if microphone {
                MIC_TARGET
            } else {
                STEREO_TARGET
            },
            stable: 0,
        }
    }

    fn push(&mut self, p: Packet) {
        let seq = p.seq;
        if self.session != p.session
            || self.rate != p.rate
            || seq.saturating_sub(self.next) >= self.slots.len() as u64
        {
            self.slots.fill_with(|| None);
            self.session = p.session;
            self.rate = p.rate;
            self.next = seq;
            self.newest = seq;
            self.running = false;
            self.offset = 0.;
        }
        if seq < self.next {
            return;
        }
        self.newest = self.newest.max(seq);
        let slot = seq as usize % self.slots.len();
        self.slots[slot] = Some(p);
    }

    fn target(&self) -> u64 {
        (self.target_ms as u64 * self.rate as u64).div_ceil(1000 * FRAMES as u64)
    }

    // Interpolate at the device rate. A small speed correction keeps the two
    // independent hardware clocks from slowly draining or filling the queue.
    pub fn render<T: Copy>(
        &mut self,
        out: &mut [T],
        channels: usize,
        hz: u32,
        convert: impl Fn(f32) -> T,
    ) {
        out.fill(convert(0.));
        while let Ok(packet) = self.input.try_recv() {
            self.push(packet);
        }
        let target = self.target();
        let mut depth = (self.newest + 1).saturating_sub(self.next);
        if self.rate == 0 || (!self.running && depth < target) {
            return;
        }
        if !self.microphone && depth > target * 2 + 4 {
            self.next = self.newest + 1 - target;
            self.offset = 0.;
            depth = target;
        }
        self.running = true;
        let error = (depth as f64 - target as f64 - 1.).clamp(-5., 5.);
        // A repaired burst may be far behind real time. Preserve the words,
        // catching up gradually instead of jumping over the recovered packets.
        let catch_up = if self.microphone {
            let extra = depth.saturating_sub(target + 4) as f64 * FRAMES as f64 / self.rate as f64;
            (extra * 0.5).min(0.10)
        } else {
            0.
        };
        let step = self.rate as f64 / hz as f64 * (1. + error * 0.00025 + catch_up);
        let mut played = false;
        for frame in out.chunks_exact_mut(channels) {
            if self.next > self.newest {
                #[cfg(any(target_os = "macos", test))]
                if self.microphone {
                    crate::mic_input::UNDERRUNS.fetch_add(1, Ordering::Relaxed);
                }
                self.running = false;
                self.offset = 0.;
                self.target_ms = (self.target_ms + 6).min(64);
                self.stable = 0;
                break;
            }
            let index = self.next as usize % self.slots.len();
            if let Some(packet) = self.slots[index].as_ref().filter(|p| p.seq == self.next) {
                let i = self.offset as usize;
                let a = packet.samples[i];
                let b = if i + 1 < FRAMES {
                    packet.samples[i + 1]
                } else {
                    self.slots[(index + 1) % self.slots.len()]
                        .as_ref()
                        .filter(|p| p.seq == self.next + 1)
                        .map_or(a, |p| p.samples[0])
                };
                let t = self.offset.fract() as f32;
                let mix = |j: usize| (a[j] as f32 * (1. - t) + b[j] as f32 * t) / 32768.;
                if channels == 1 {
                    frame[0] = convert((mix(0) + mix(1)) * 0.5);
                } else {
                    frame[0] = convert(mix(0));
                    frame[1] = convert(mix(1));
                }
                played = true;
            }
            self.offset += step;
            if self.offset >= FRAMES as f64 {
                self.slots[index] = None;
                self.next += 1;
                self.offset -= FRAMES as f64;
            }
        }
        if played {
            self.rendered.store(true, Ordering::Relaxed);
            self.stable += (out.len() / channels) as u32;
            if self.stable > hz * 15 {
                let floor = if self.microphone {
                    MIC_TARGET
                } else {
                    STEREO_TARGET
                };
                self.target_ms = self.target_ms.saturating_sub(2).max(floor);
                self.stable = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reorders_drops_duplicates_and_limits_underruns() {
        let (tx, rx) = crossbeam_channel::bounded(20);
        let mut p = Player::new(rx, Arc::default());
        let send = |seq| {
            tx.send(Packet {
                seq,
                rate: 48000,
                session: [1; 16],
                samples: Box::new([[seq as i16 * 100, -100]; FRAMES]),
            })
            .unwrap()
        };
        for seq in [1, 3, 2, 2] {
            send(seq);
        }
        let mut out = [1.; FRAMES * 2];
        p.render(&mut out, 2, 48000, |x| x);
        assert_eq!(out[0], 0.);
        send(5);
        send(6);
        let mut buffer = vec![0.; FRAMES * 2 * 7];
        p.render(&mut buffer, 2, 48000, |x| x);
        for (i, s) in [1, 2, 3, 0, 5, 6, 0].iter().enumerate() {
            assert_eq!(buffer[i * FRAMES * 2 + 20] * 32768., (s * 100) as f32);
        }
        assert!(p.target_ms > 24);
        send(3);
        p.render(&mut out, 2, 44100, |x| x);
        assert!(out.iter().all(|v| *v == 0.));
    }
}
