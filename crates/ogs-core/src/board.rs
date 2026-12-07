use crate::pedal::Pedal;
use ogs_dsp::smoother::Smoother;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PedalKind {
    // Slot 0 (green): Tube Screamer circuit.
    #[serde(rename = "green-overdrive", alias = "green-distortion")]
    GreenOverdrive,
    // Slot 1 (amber): Boss DS-1 circuit.
    #[serde(rename = "amber-distortion", alias = "amber-screamer")]
    AmberDistortion,
    #[serde(rename = "blue-chorus-vibrato")]
    BlueChorusVibrato,
    #[serde(rename = "phase-90", alias = "phase90")]
    Phase90,
    #[serde(rename = "digital-delay-3", alias = "digital-delay3")]
    DigitalDelay3,
    #[serde(rename = "analog-delay-2", alias = "analog-delay2")]
    AnalogDelay2,
    #[serde(rename = "cab-sim")]
    CabSim,
}

pub const PEDAL_KINDS: [PedalKind; 7] = [
    PedalKind::GreenOverdrive,
    PedalKind::AmberDistortion,
    PedalKind::BlueChorusVibrato,
    PedalKind::Phase90,
    PedalKind::DigitalDelay3,
    PedalKind::AnalogDelay2,
    PedalKind::CabSim,
];

impl PedalKind {
    pub fn id(self) -> &'static str {
        match self {
            Self::GreenOverdrive => "green-overdrive",
            Self::AmberDistortion => "amber-distortion",
            Self::BlueChorusVibrato => "blue-chorus-vibrato",
            Self::Phase90 => "phase-90",
            Self::DigitalDelay3 => "digital-delay-3",
            Self::AnalogDelay2 => "analog-delay-2",
            Self::CabSim => "cab-sim",
        }
    }
    pub fn from_id(id: &str) -> Option<Self> {
        // Legacy ids from before the green/amber role swap stay loadable.
        match id {
            "green-distortion" => return Some(Self::GreenOverdrive),
            "amber-screamer" => return Some(Self::AmberDistortion),
            _ => {}
        }
        PEDAL_KINDS.iter().copied().find(|k| k.id() == id)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BoardSlot {
    pub kind: PedalKind,
    pub enabled: bool,
    /// Parameter values keyed by control id (0..1 normalized).
    pub params: Vec<(String, f32)>,
}

impl BoardSlot {
    pub fn new(kind: PedalKind) -> Self {
        Self {
            kind,
            enabled: true,
            params: Vec::new(),
        }
    }
    pub fn get(&self, id: &str) -> Option<f32> {
        self.params.iter().find(|(k, _)| k == id).map(|(_, v)| *v)
    }
    pub fn set(&mut self, id: &str, value: f32) {
        if let Some(p) = self.params.iter_mut().find(|(k, _)| k == id) {
            p.1 = value;
        } else {
            self.params.push((id.to_string(), value));
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Board {
    /// Slots in current chain order.
    pub slots: Vec<BoardSlot>,
    pub input_gain_db: f32,
    pub output_gain_db: f32,
}

impl Default for Board {
    fn default() -> Self {
        Self {
            slots: PEDAL_KINDS.iter().copied().map(BoardSlot::new).collect(),
            input_gain_db: 0.0,
            output_gain_db: 0.0,
        }
    }
}

impl Board {
    pub fn slot(&self, kind: PedalKind) -> Option<&BoardSlot> {
        self.slots.iter().find(|s| s.kind == kind)
    }
    pub fn slot_mut(&mut self, kind: PedalKind) -> Option<&mut BoardSlot> {
        self.slots.iter_mut().find(|s| s.kind == kind)
    }
    pub fn move_slot(&mut self, from: usize, to: usize) {
        if from >= self.slots.len() || to >= self.slots.len() || from == to {
            return;
        }
        let item = self.slots.remove(from);
        self.slots.insert(to, item);
    }
    pub fn index_of(&self, kind: PedalKind) -> Option<usize> {
        self.slots.iter().position(|s| s.kind == kind)
    }

    pub fn order_ids(&self) -> Vec<String> {
        self.slots.iter().map(|s| s.kind.id().to_string()).collect()
    }

    pub fn set_order_from_ids(&mut self, ids: &[String]) {
        let mut new_slots: Vec<BoardSlot> = Vec::with_capacity(self.slots.len());
        for id in ids {
            if let Some(kind) = PedalKind::from_id(id) {
                if let Some(pos) = self.slots.iter().position(|s| s.kind == kind) {
                    new_slots.push(self.slots.remove(pos));
                }
            }
        }
        // append any missing
        for slot in self.slots.drain(..) {
            if !new_slots.iter().any(|s| s.kind == slot.kind) {
                new_slots.push(slot);
            }
        }
        self.slots = new_slots;
    }
}

/// Runtime board holding DSP instances. Not RT-allocating after prepare.
pub struct BoardRuntime {
    pub pedals: Vec<Box<dyn Pedal>>, // canonical order by PEDAL_KINDS
    pub order: [usize; 7],           // indices into pedals in chain order
    pub enabled: [bool; 7],
    /// Input gain in linear units. This is the target: [`BoardRuntime::process`]
    /// glides the applied gain towards it per sample.
    pub input_gain: f32,
    /// Output gain in linear units; the target, like [`Self::input_gain`].
    pub output_gain: f32,
    input_smoother: Smoother,
    output_smoother: Smoother,
}

/// Time constant of the global input/output gain glide.
const GAIN_SMOOTHING_MS: f32 = 10.0;

impl BoardRuntime {
    pub fn new(pedals: Vec<Box<dyn Pedal>>) -> Self {
        assert_eq!(pedals.len(), 7);
        Self {
            pedals,
            order: [0, 1, 2, 3, 4, 5, 6],
            enabled: [true; 7],
            input_gain: 1.0,
            output_gain: 1.0,
            input_smoother: Smoother::new(1.0),
            output_smoother: Smoother::new(1.0),
        }
    }

    pub fn prepare(&mut self, sample_rate: f32, max_block: usize) {
        for p in &mut self.pedals {
            p.prepare(sample_rate, max_block);
        }
        self.set_sample_rate(sample_rate);
        self.snap_gains();
    }
    pub fn reset(&mut self) {
        for p in &mut self.pedals {
            p.reset();
        }
        // A reset puts the board back on its current gains instead of gliding
        // from wherever the last block stopped.
        self.snap_gains();
    }

    fn set_sample_rate(&mut self, sample_rate: f32) {
        self.input_smoother
            .set_time_ms(sample_rate, GAIN_SMOOTHING_MS);
        self.output_smoother
            .set_time_ms(sample_rate, GAIN_SMOOTHING_MS);
    }

    fn snap_gains(&mut self) {
        self.input_smoother.reset(self.input_gain);
        self.output_smoother.reset(self.output_gain);
    }

    /// Sets the input gain target (linear). The change is glided per sample.
    pub fn set_input_gain(&mut self, gain: f32) {
        self.input_gain = gain;
        self.input_smoother.set_target(gain);
    }

    /// Sets the output gain target (linear). The change is glided per sample.
    pub fn set_output_gain(&mut self, gain: f32) {
        self.output_gain = gain;
        self.output_smoother.set_target(gain);
    }

    /// RT-safe processing.
    pub fn process(&mut self, buffer: &mut [f32]) {
        // Re-read the targets once per block so a direct write to the gain
        // fields (still public for presets and tests) is smoothed too.
        self.input_smoother.set_target(self.input_gain);
        self.output_smoother.set_target(self.output_gain);
        for s in buffer.iter_mut() {
            *s *= self.input_smoother.next();
        }
        for &idx in &self.order {
            if idx < self.pedals.len() && self.enabled[idx] {
                self.pedals[idx].process(buffer);
            }
        }
        for s in buffer.iter_mut() {
            *s *= self.output_smoother.next();
        }
    }

    pub fn set_enabled(&mut self, kind_index: usize, on: bool) {
        if kind_index < 7 {
            self.enabled[kind_index] = on;
        }
    }

    /// Applies a preset board to the runtime.
    ///
    /// Each pedal gets its parameters and is then reset: a preset or program
    /// change is a jump to a new patch, so the smoothers snap to the new values
    /// (instead of sweeping a delay time from the old patch) and the delay
    /// lines and filter state start clean.
    pub fn sync_from_board(&mut self, board: &Board) {
        // sync order and enabled and params
        let mut new_order = [0usize; 7];
        let mut count = 0;
        // A malformed preset can contain more than seven slots; only the first
        // seven are meaningful, and duplicate kinds are ignored so the result is
        // always a valid permutation.
        for slot in board.slots.iter().take(7) {
            if let Some(idx) = PEDAL_KINDS.iter().position(|k| *k == slot.kind) {
                if new_order[..count].contains(&idx) {
                    continue;
                }
                new_order[count] = idx;
                self.enabled[idx] = slot.enabled;
                for (id, v) in &slot.params {
                    // Non-finite values are skipped; the rest are clamped to 0..1.
                    if let Some(v) = sanitize_param(*v) {
                        self.pedals[idx].set_param(id, v);
                    }
                }
                // Parameters first, then a reset so the smoothers snap to them.
                self.pedals[idx].reset();
                count += 1;
            }
        }
        // append any missing (shouldn't happen with a well-formed preset)
        for i in 0..7 {
            if !new_order[..count].contains(&i) && count < 7 {
                new_order[count] = i;
                count += 1;
            }
        }
        self.order = new_order;
        self.set_input_gain(db_to_gain(sanitize_gain_db(board.input_gain_db)));
        self.set_output_gain(db_to_gain(sanitize_gain_db(board.output_gain_db)));
    }

    pub fn pedal_mut(&mut self, kind_index: usize) -> Option<&mut Box<dyn Pedal>> {
        self.pedals.get_mut(kind_index)
    }
}

/// Lowest input/output gain in dB; matches the host parameter range.
pub const GAIN_DB_MIN: f32 = -24.0;
/// Highest input/output gain in dB; matches the host parameter range.
pub const GAIN_DB_MAX: f32 = 24.0;

/// Clamps a gain in dB to the host range. Non-finite input falls back to 0 dB.
pub fn sanitize_gain_db(db: f32) -> f32 {
    if db.is_finite() {
        db.clamp(GAIN_DB_MIN, GAIN_DB_MAX)
    } else {
        0.0
    }
}

/// Clamps a normalized parameter value to 0..1. Returns `None` if non-finite.
pub fn sanitize_param(v: f32) -> Option<f32> {
    v.is_finite().then(|| v.clamp(0.0, 1.0))
}

pub fn db_to_gain(db: f32) -> f32 {
    10.0f32.powf(db / 20.0)
}

/// Encode a permutation of 0..n into a Lehmer-code index.
pub fn perm_to_index(order: &[usize]) -> u32 {
    let n = order.len();
    let mut elems: Vec<usize> = (0..n).collect();
    let mut idx: u32 = 0;
    for (i, &ord_i) in order.iter().enumerate().take(n) {
        let pos = elems.iter().position(|&x| x == ord_i).unwrap_or(0);
        idx = idx * (n - i) as u32 + pos as u32;
        elems.remove(pos);
    }
    idx
}

/// Decode a Lehmer-code index into a permutation of 0..n.
pub fn index_to_perm(mut idx: u32, n: usize) -> Vec<usize> {
    // factorial weights
    let mut facts = vec![1u32; n + 1];
    for i in 1..=n {
        facts[i] = facts[i - 1] * i as u32;
    }
    let total = facts[n];
    if total == 0 {
        return (0..n).collect();
    }
    idx %= total;
    let mut elems: Vec<usize> = (0..n).collect();
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let f = facts[n - 1 - i];
        let pos = (idx / f) as usize;
        idx %= f;
        let pos = pos.min(elems.len() - 1);
        out.push(elems.remove(pos));
    }
    out
}

/// Convenience: 7-pedal order <-> index.
pub fn order7_to_index(order: &[usize; 7]) -> i32 {
    perm_to_index(order) as i32
}
pub fn index_to_order7(idx: i32) -> [usize; 7] {
    let v = index_to_perm(idx.max(0) as u32, 7);
    let mut out = [0usize; 7];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = *v.get(i).unwrap_or(&i);
    }
    out
}

/// Decode a 7-slot Lehmer-code index into `out` without allocating.
///
/// Equivalent to [`index_to_order7`] but writes into a caller-provided array so
/// the audio thread can update the chain order without touching the heap.
pub fn index_to_order7_into(idx: i32, out: &mut [usize; 7]) {
    // 0!..7!
    const FACT: [u32; 8] = [1, 1, 2, 6, 24, 120, 720, 5040];
    let total = FACT[7];
    let mut idx = (idx.max(0) as u32) % total;
    let mut elems = [0usize, 1, 2, 3, 4, 5, 6];
    let mut len = 7usize;
    for (i, slot) in out.iter_mut().enumerate() {
        let f = FACT[6 - i];
        let mut pos = (idx / f) as usize;
        idx %= f;
        if pos >= len {
            pos = len - 1;
        }
        *slot = elems[pos];
        // Compact the remaining elements in place instead of using a Vec.
        for j in pos..len - 1 {
            elems[j] = elems[j + 1];
        }
        len -= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pedal::{Pedal, PedalCategory, PedalMeta};

    struct NoopPedal;

    static NOOP_META: PedalMeta = PedalMeta {
        id: "noop",
        display_name_generic: "Noop",
        inspired_by: "",
        brand_inspired: "",
        category: PedalCategory::Delay,
        controls: &[],
        short_description: "",
    };

    impl Pedal for NoopPedal {
        fn meta(&self) -> &'static PedalMeta {
            &NOOP_META
        }
        fn prepare(&mut self, _sample_rate: f32, _max_block: usize) {}
        fn reset(&mut self) {}
        fn process(&mut self, _buffer: &mut [f32]) {}
        fn set_param(&mut self, _id: &str, _value: f32) {}
        fn get_param(&self, _id: &str) -> f32 {
            0.0
        }
    }

    fn noop_pedals() -> Vec<Box<dyn Pedal>> {
        (0..7)
            .map(|_| Box::new(NoopPedal) as Box<dyn Pedal>)
            .collect()
    }

    #[test]
    fn index_to_order7_into_matches_allocating_version() {
        for idx in 0..5040 {
            let expected = index_to_order7(idx);
            let mut actual = [usize::MAX; 7];
            index_to_order7_into(idx, &mut actual);
            assert_eq!(actual, expected, "index {idx}");
        }
    }

    #[test]
    fn index_to_order7_into_handles_out_of_range_indices() {
        for idx in [-12345, -1, 5040, 5041, 10000] {
            let expected = index_to_order7(idx);
            let mut actual = [usize::MAX; 7];
            index_to_order7_into(idx, &mut actual);
            assert_eq!(actual, expected, "index {idx}");
        }
    }

    #[test]
    fn sync_from_board_ignores_extra_and_duplicate_slots() {
        let mut board = Board::default();
        // Duplicate inside the first seven slots plus an extra eighth slot.
        board
            .slots
            .insert(1, BoardSlot::new(PedalKind::GreenOverdrive));
        board.slots.push(BoardSlot::new(PedalKind::CabSim));
        assert!(board.slots.len() > 7);

        let mut runtime = BoardRuntime::new(noop_pedals());
        runtime.sync_from_board(&board);

        let mut order = runtime.order;
        order.sort_unstable();
        assert_eq!(order, [0, 1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn input_gain_changes_glide_instead_of_jumping() {
        let mut runtime = BoardRuntime::new(noop_pedals());
        runtime.prepare(48_000.0, 4096);
        // Start on unity, then ask for +6 dB.
        runtime.set_input_gain(2.0);

        let mut block = vec![1.0f32; 4096];
        runtime.process(&mut block);

        // First sample stays next to the old gain: no click at the block edge.
        assert!(
            (block[0] - 1.0).abs() < 0.01,
            "first sample jumped to {}",
            block[0]
        );
        // A 10 ms one-pole covers ~8.5 time constants in 4096 samples, so the
        // end of the block is already at the new gain.
        assert!(
            (block[block.len() - 1] - 2.0).abs() < 0.01,
            "last sample did not reach the target: {}",
            block[block.len() - 1]
        );
        // The glide is a smooth ramp, not a step.
        let max_step = block
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0f32, f32::max);
        assert!(max_step < 0.02, "gain jumped by {max_step} in one sample");
        assert!(block.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn process_bounds_output_for_extreme_preset_gain() {
        let mut runtime = BoardRuntime::new(noop_pedals());
        runtime.prepare(48_000.0, 4096);

        // Both fields are outside the host range; sync_from_board clamps each to
        // +/- 24 dB. The processed peak must stay finite and within the combined
        // gain bound (about 251x for a unit input).
        let mut board = Board {
            input_gain_db: 1e30,
            output_gain_db: 1e30,
            ..Board::default()
        };
        runtime.sync_from_board(&board);
        runtime.reset();
        let mut block = vec![1.0f32; 4096];
        runtime.process(&mut block);
        let peak = block.iter().map(|v| v.abs()).fold(0.0f32, f32::max);
        let bound = db_to_gain(GAIN_DB_MAX * 2.0) + 0.01;
        assert!(block.iter().all(|v| v.is_finite()));
        assert!(peak <= bound, "peak {peak} exceeded bound {bound}");

        // Non-finite gains fall back to 0 dB instead of poisoning the smoother
        // or the output buffer.
        board.input_gain_db = 0.0;
        board.output_gain_db = f32::NAN;
        runtime.sync_from_board(&board);
        runtime.reset();
        let mut block = vec![1.0f32; 4096];
        runtime.process(&mut block);
        let peak = block.iter().map(|v| v.abs()).fold(0.0f32, f32::max);
        assert!(block.iter().all(|v| v.is_finite()));
        assert!(
            peak <= db_to_gain(GAIN_DB_MAX) + 0.01,
            "peak {peak} exceeded the input-only gain bound"
        );
    }

    #[test]
    fn output_gain_glides_and_reset_snaps_to_the_target() {
        let mut runtime = BoardRuntime::new(noop_pedals());
        runtime.prepare(48_000.0, 64);
        runtime.set_output_gain(0.5);

        let mut block = vec![1.0f32; 64];
        runtime.process(&mut block);
        assert!((block[0] - 1.0).abs() < 0.01);
        assert!((block[63] - 0.5).abs() > 0.01, "glide finished too early");

        // reset() puts the smoother straight on the target.
        runtime.reset();
        let mut block = vec![1.0f32; 64];
        runtime.process(&mut block);
        assert!(block.iter().all(|v| (v - 0.5).abs() < 1e-6));
    }

    #[test]
    fn sync_from_board_applies_params_and_resets_pedals() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::Arc;

        struct ResetCounter {
            saw_param: Arc<AtomicBool>,
            resets: Arc<AtomicUsize>,
            reset_before_params: Arc<AtomicUsize>,
        }
        static COUNTER_META: PedalMeta = PedalMeta {
            id: "counter",
            display_name_generic: "Counter",
            inspired_by: "",
            brand_inspired: "",
            category: PedalCategory::Delay,
            controls: &[],
            short_description: "",
        };
        impl Pedal for ResetCounter {
            fn meta(&self) -> &'static PedalMeta {
                &COUNTER_META
            }
            fn prepare(&mut self, _sample_rate: f32, _max_block: usize) {}
            fn reset(&mut self) {
                // A reset that runs before the preset parameters is the bug this
                // test guards against: the pedal would clear its state and then
                // receive new targets afterwards.
                if !self.saw_param.load(Ordering::Relaxed) {
                    self.reset_before_params.fetch_add(1, Ordering::Relaxed);
                }
                self.resets.fetch_add(1, Ordering::Relaxed);
            }
            fn process(&mut self, _buffer: &mut [f32]) {}
            fn set_param(&mut self, _id: &str, _value: f32) {
                self.saw_param.store(true, Ordering::Relaxed);
            }
            fn get_param(&self, _id: &str) -> f32 {
                0.0
            }
        }

        let resets = Arc::new(AtomicUsize::new(0));
        let reset_before_params = Arc::new(AtomicUsize::new(0));
        let pedals: Vec<Box<dyn Pedal>> = (0..7)
            .map(|_| {
                Box::new(ResetCounter {
                    saw_param: Arc::new(AtomicBool::new(false)),
                    resets: resets.clone(),
                    reset_before_params: reset_before_params.clone(),
                }) as Box<dyn Pedal>
            })
            .collect();
        let mut runtime = BoardRuntime::new(pedals);

        // Every slot carries a parameter, so each pedal must see `set_param`
        // before its reset.
        let mut board = Board::default();
        for slot in &mut board.slots {
            slot.set("gain", 1.0);
        }
        runtime.sync_from_board(&board);

        // A preset apply is a jump to a new patch: every pedal is reset so the
        // F6 smoothers snap to the new values instead of sweeping.
        assert_eq!(resets.load(Ordering::Relaxed), 7);
        assert_eq!(
            reset_before_params.load(Ordering::Relaxed),
            0,
            "reset ran before the preset parameters were applied"
        );
    }

    #[test]
    fn sync_from_board_clamps_gains_and_params() {
        use std::sync::{Arc, Mutex};

        struct Recorder(Arc<Mutex<Vec<f32>>>);
        impl Pedal for Recorder {
            fn meta(&self) -> &'static PedalMeta {
                &NOOP_META
            }
            fn prepare(&mut self, _sample_rate: f32, _max_block: usize) {}
            fn reset(&mut self) {}
            fn process(&mut self, _buffer: &mut [f32]) {}
            fn set_param(&mut self, _id: &str, value: f32) {
                self.0.lock().unwrap().push(value);
            }
            fn get_param(&self, _id: &str) -> f32 {
                0.0
            }
        }

        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut pedals = noop_pedals();
        pedals[0] = Box::new(Recorder(seen.clone()));
        let mut runtime = BoardRuntime::new(pedals);

        let mut board = Board {
            input_gain_db: 400.0,
            output_gain_db: 300.0,
            ..Board::default()
        };
        board.slots[0].params = vec![
            ("a".into(), 5.0),
            ("b".into(), -3.0),
            ("c".into(), f32::NAN),
            ("d".into(), f32::INFINITY),
        ];
        runtime.sync_from_board(&board);

        assert_eq!(*seen.lock().unwrap(), vec![1.0, 0.0]);
        assert!((runtime.input_gain - db_to_gain(GAIN_DB_MAX)).abs() < 1e-3);
        assert!((runtime.output_gain - db_to_gain(GAIN_DB_MAX)).abs() < 1e-3);

        board.output_gain_db = f32::NAN;
        runtime.sync_from_board(&board);
        assert!((runtime.output_gain - 1.0).abs() < 1e-6);
    }
}
