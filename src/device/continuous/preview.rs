use crate::capture::indexed::TILE;
use slogic_usb::{SampleSlice, Samples};
use std::collections::VecDeque;

const BINS: usize = 512;
const TAIL_SAMPLES: usize = 8192;
const STARTUP_WINDOW_SAMPLES: usize = 16_384;
const STARTUP_BIN_SAMPLES: usize = 64;

#[derive(Clone, Copy)]
pub struct Bin {
    pub count: usize,
    pub ever_high: u16,
    pub always_high: u16,
}

impl Default for Bin {
    fn default() -> Self {
        Self {
            count: 0,
            ever_high: 0,
            always_high: u16::MAX,
        }
    }
}

pub struct Preview {
    pub rate: u64,
    pub inputs: u16,
    pub first: usize,
    pub end: usize,
    pub bins: Vec<Bin>,
    pub tail: Option<Samples>,
}

fn sample_tail(samples: SampleSlice<'_>) -> Samples {
    let mut tail = Samples::new(samples.width());
    tail.append(samples.slice(samples.len().saturating_sub(TAIL_SAMPLES)..samples.len()));
    tail
}

pub(super) fn startup(rate: u64, inputs: u16, samples: SampleSlice<'_>) -> Preview {
    let end = samples.len().min(STARTUP_WINDOW_SAMPLES);
    let bins = (0..end)
        .step_by(STARTUP_BIN_SAMPLES)
        .map(|start| {
            let stop = (start + STARTUP_BIN_SAMPLES).min(end);
            let (ever_high, always_high) = samples
                .slice(start..stop)
                .iter()
                .fold((0, u16::MAX), |(high, low), sample| {
                    (high | sample, low & sample)
                });
            Bin {
                count: stop - start,
                ever_high,
                always_high,
            }
        })
        .collect();
    Preview {
        rate,
        inputs,
        first: 0,
        end,
        bins,
        tail: Some(sample_tail(samples.slice(0..end))),
    }
}

pub(super) struct Rolling {
    full: VecDeque<Bin>,
    partial: Bin,
    rate: u64,
    inputs: u16,
    end: usize,
    per_bin: usize,
    published: usize,
    tail: Option<Samples>,
}

impl Rolling {
    pub(super) fn new(rate: u64, inputs: u16) -> Self {
        // Aim for a quarter second while keeping the disk writer's tile alignment.
        let per_bin = (rate as usize)
            .div_ceil(4 * BINS)
            .next_multiple_of(TILE)
            .max(TILE);
        Self {
            full: VecDeque::with_capacity(BINS),
            partial: Bin::default(),
            rate,
            inputs,
            end: 0,
            per_bin,
            published: 0,
            tail: None,
        }
    }

    pub(super) fn remember(&mut self, samples: &Samples) {
        let tail = self
            .tail
            .get_or_insert_with(|| Samples::new(samples.width()));
        tail.clear();
        tail.append(samples.slice(samples.len().saturating_sub(TAIL_SAMPLES)..samples.len()));
    }

    pub(super) fn push(&mut self, count: usize, (high, low): (u16, u16)) {
        self.end += count;
        self.partial.count += count;
        self.partial.ever_high |= high;
        self.partial.always_high &= low;
        debug_assert!(self.partial.count <= self.per_bin);
        if self.partial.count == self.per_bin {
            if self.full.len() == BINS {
                self.full.pop_front();
            }
            self.full.push_back(std::mem::take(&mut self.partial));
        }
    }

    pub(super) fn snapshot(&mut self) -> Option<Preview> {
        if self.published == self.end {
            return None;
        }
        self.published = self.end;
        let tail = (self.partial.count != 0).then_some(self.partial);
        let skip = usize::from(tail.is_some() && self.full.len() == BINS);
        let bins = self.full.iter().skip(skip).copied().chain(tail).collect();
        let first = self.end - (self.full.len() - skip) * self.per_bin - self.partial.count;
        Some(Preview {
            rate: self.rate,
            inputs: self.inputs,
            first,
            end: self.end,
            bins,
            tail: self.tail.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::waveform::LiveDrawing;
    use eframe::egui::{self, Mesh, Pos2, Rect, Shape, vec2};
    use std::sync::Arc;

    fn draw_preview(
        ctx: &egui::Context,
        drawing: &mut LiveDrawing,
        preview: &Arc<Preview>,
    ) -> Arc<Mesh> {
        let bounds = Rect::from_min_size(Pos2::ZERO, vec2(560.0, 330.0));
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(bounds),
                ..Default::default()
            },
            |ui| drawing.draw(ui, bounds, Some(preview), None),
        );
        output.textures_delta.clear();
        output
            .shapes
            .into_iter()
            .find_map(|shape| match shape.shape {
                Shape::Mesh(mesh) => Some(mesh),
                _ => None,
            })
            .unwrap()
    }

    #[test]
    fn rolling_preview_preserves_pulses_and_drops_only_old_bins() {
        let mut live = Rolling::new(8_000_000, 3);
        assert_eq!(live.per_bin, 4 * TILE);
        for index in 0..(BINS * 4 + 8) {
            live.push(TILE, (1 | (u16::from(index == BINS * 4 + 4) * 2), 1));
        }
        live.push(5, (2, 2));
        let snapshot = live.snapshot().unwrap();
        assert_eq!(snapshot.bins.len(), BINS);
        assert_eq!(snapshot.first, 12 * TILE);
        assert_eq!(
            snapshot.end - snapshot.first,
            snapshot.bins.iter().map(|bin| bin.count).sum::<usize>()
        );
        let pulse = snapshot.bins[BINS - 2];
        assert_eq!((pulse.ever_high, pulse.always_high), (3, 1));
        assert_eq!(snapshot.bins.last().unwrap().count, 5);
        assert!(live.snapshot().is_none());
    }

    #[test]
    fn the_live_snapshot_preserves_exact_samples_at_its_latest_end() {
        let data: Samples = (0..(TAIL_SAMPLES + 5))
            .map(|n| (n % 16) as u16)
            .collect::<Vec<_>>()
            .into();
        let mut live = Rolling::new(20_000_000, 15);
        for index in (0..data.len()).step_by(TILE) {
            live.push(TILE.min(data.len() - index), (15, 0));
        }
        live.remember(&data);
        let snapshot = live.snapshot().unwrap();
        let tail = snapshot.tail.unwrap();
        assert_eq!(snapshot.end, data.len());
        assert_eq!(tail.len(), TAIL_SAMPLES);
        assert_eq!(tail.value(0), 5);
        assert_eq!(tail.value(tail.len() - 1), data.value(data.len() - 1));
    }

    #[test]
    fn live_view_draws_stable_levels_and_activity_at_narrow_width() {
        let mut live = Rolling::new(1_000_000, 3);
        live.push(TILE, (0, 0));
        live.push(TILE, (1, 1));
        live.push(TILE, (3, 1));
        let preview = Arc::new(live.snapshot().unwrap());
        let mut drawing = LiveDrawing::default();
        let ctx = egui::Context::default();
        let first = draw_preview(&ctx, &mut drawing, &preview);
        assert!(first.vertices.len() >= 16);
        assert!(first.vertices.iter().any(|vertex| vertex.color.a() < 255));
        assert!(Arc::ptr_eq(
            &first,
            &draw_preview(&ctx, &mut drawing, &preview)
        ));
    }

    #[test]
    fn latest_samples_zoom_shows_a_pulse_hidden_by_the_summary_bin() {
        let mut samples = vec![0; 4096];
        samples[4090] = 1;
        let samples = Samples::from(samples);
        let mut live = Rolling::new(20_000_000, 1);
        for index in (0..samples.len()).step_by(TILE) {
            live.push(TILE, (u16::from(index + TILE == samples.len()), 0));
        }
        live.remember(&samples);
        let preview = Arc::new(live.snapshot().unwrap());
        let mut drawing = LiveDrawing::default();
        let ctx = egui::Context::default();
        let overview = draw_preview(&ctx, &mut drawing, &preview);
        assert!(
            overview
                .vertices
                .iter()
                .any(|vertex| vertex.color.a() < 255)
        );
        drawing.latest();
        let zoomed = draw_preview(&ctx, &mut drawing, &preview);
        assert!(!Arc::ptr_eq(&overview, &zoomed));
        assert!(zoomed.vertices.iter().all(|vertex| vertex.color.a() == 255));
        assert!(zoomed.vertices.len() >= 12);
    }
}
