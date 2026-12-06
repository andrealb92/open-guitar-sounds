use serde::{Deserialize, Serialize};

/// Maximum number of MIDI mappings kept in memory for learning.
///
/// The mapping buffer is reserved up front (`MidiMap::new` and
/// `MidiMap::reserve_capacity`) so [`MidiMap::on_cc`] never allocates on the
/// audio thread. A learn that would exceed this cap, or the buffer's reserved
/// capacity, is refused without removing existing mappings; the learn target
/// stays armed.
pub const MAX_MIDI_MAPPINGS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum MidiTarget {
    PedalParam { pedal: String, param: String },
    PedalBypass { pedal: String },
    InputGain,
    OutputGain,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MidiMapping {
    pub cc: u8,
    pub channel: Option<u8>, // None = omni
    pub target: MidiTarget,
    pub min: f32,
    pub max: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MidiMap {
    pub mappings: Vec<MidiMapping>,
    /// When Some, next CC received binds to this target.
    #[serde(skip)]
    pub learn_target: Option<MidiTarget>,
}

impl Default for MidiMap {
    fn default() -> Self {
        // Reserve up front so learning on the audio thread never reallocates.
        Self {
            mappings: Vec::with_capacity(MAX_MIDI_MAPPINGS),
            learn_target: None,
        }
    }
}

impl MidiMap {
    pub fn new() -> Self {
        Self::default()
    }

    /// Restore the learning headroom after deserialization or a clone.
    ///
    /// Call this off the audio thread (setup, preset load, background preset
    /// loader) so later [`MidiMap::on_cc`] calls cannot allocate. Maps with more
    /// than [`MAX_MIDI_MAPPINGS`] entries are left untouched.
    pub fn reserve_capacity(&mut self) {
        if self.mappings.len() < MAX_MIDI_MAPPINGS && self.mappings.capacity() < MAX_MIDI_MAPPINGS {
            self.mappings
                .reserve(MAX_MIDI_MAPPINGS - self.mappings.len());
        }
    }

    pub fn begin_learn(&mut self, target: MidiTarget) {
        self.learn_target = Some(target);
    }
    pub fn cancel_learn(&mut self) {
        self.learn_target = None;
    }

    /// Bind the armed learn target to a CC.
    ///
    /// Returns a reference to the newly created mapping's target, or `None`
    /// when no learn is armed or when keeping the mapping would exceed
    /// [`MAX_MIDI_MAPPINGS`] or the reserved capacity. In the refusal case no
    /// existing mapping is removed and the learn target stays armed. The target
    /// is moved into the mapping and never cloned here, so this is safe to call
    /// on the audio thread.
    pub fn on_cc(&mut self, cc: u8, channel: u8, _value: u8) -> Option<&MidiTarget> {
        let target = self.learn_target.take()?;
        // Decide before mutating: a learn must not delete existing mappings
        // only to then refuse the new one.
        let remove_count = self
            .mappings
            .iter()
            .filter(|m| m.cc == cc && m.channel.map(|c| c == channel).unwrap_or(true))
            .count();
        let new_len = self.mappings.len() - remove_count + 1;
        if new_len > MAX_MIDI_MAPPINGS || new_len > self.mappings.capacity() {
            self.learn_target = Some(target);
            return None;
        }
        // Replace any mapping on the same cc/channel (same target included).
        self.mappings
            .retain(|m| !(m.cc == cc && m.channel.map(|c| c == channel).unwrap_or(true)));
        self.mappings.push(MidiMapping {
            cc,
            channel: Some(channel),
            target,
            min: 0.0,
            max: 1.0,
        });
        self.mappings.last().map(|m| &m.target)
    }

    /// Iterate over the mappings matching a CC, yielding target references.
    ///
    /// Targets are borrowed instead of cloned so this is allocation-free on the
    /// audio thread.
    pub fn value_for(
        &self,
        cc: u8,
        channel: u8,
        value7: u8,
    ) -> impl Iterator<Item = (&MidiTarget, f32)> + '_ {
        let norm = (value7 as f32) / 127.0;
        self.mappings
            .iter()
            .filter(move |m| m.cc == cc && m.channel.map(|c| c == channel).unwrap_or(true))
            .map(move |m| {
                let v = m.min + norm * (m.max - m.min);
                (&m.target, v)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_reserves_learning_capacity() {
        let map = MidiMap::new();
        assert!(map.mappings.capacity() >= MAX_MIDI_MAPPINGS);
    }

    #[test]
    fn reserve_capacity_restores_headroom_after_clone() {
        let mut map = MidiMap::default();
        map.begin_learn(MidiTarget::InputGain);
        map.on_cc(20, 1, 0);
        let mut cloned = map.clone();
        // A Vec clone only guarantees capacity for its current length.
        cloned.reserve_capacity();
        assert!(cloned.mappings.capacity() >= MAX_MIDI_MAPPINGS);
    }

    #[test]
    fn value_for_borrows_targets_without_cloning() {
        let mut map = MidiMap::new();
        map.begin_learn(MidiTarget::OutputGain);
        map.on_cc(21, 3, 0);

        let mut values = map.value_for(21, 3, 127);
        let (target, value) = values.next().expect("mapping");
        assert!(std::ptr::eq(target, &map.mappings[0].target));
        assert_eq!(*target, MidiTarget::OutputGain);
        assert_eq!(value, 1.0);
        assert!(values.next().is_none());
    }

    #[test]
    fn on_cc_moves_target_and_keeps_capacity() {
        let mut map = MidiMap::new();
        let capacity = map.mappings.capacity();
        assert!(capacity >= MAX_MIDI_MAPPINGS);

        map.begin_learn(MidiTarget::PedalParam {
            pedal: "green-overdrive".to_string(),
            param: "drive".to_string(),
        });
        let learned = map.on_cc(74, 1, 64).expect("mapping").clone();
        assert_eq!(map.mappings.len(), 1);
        assert_eq!(map.mappings.capacity(), capacity);
        assert_eq!(map.mappings[0].target, learned);
        assert!(map.learn_target.is_none());
    }

    #[test]
    fn on_cc_replaces_mapping_when_exactly_full() {
        let mut map = MidiMap::new();
        let capacity = map.mappings.capacity();
        for i in 0..capacity {
            map.begin_learn(MidiTarget::InputGain);
            assert!(map.on_cc(i as u8, 0, 0).is_some());
        }

        // Replacing an existing cc/channel keeps the map at capacity.
        map.begin_learn(MidiTarget::OutputGain);
        assert!(map.on_cc(5, 0, 0).is_some());
        assert_eq!(map.mappings.len(), capacity);
        let mut matches = map.value_for(5, 0, 0);
        let (target, _) = matches.next().expect("mapping");
        assert_eq!(*target, MidiTarget::OutputGain);
        assert!(matches.next().is_none());
    }

    #[test]
    fn on_cc_does_not_delete_mappings_when_over_cap() {
        let mut map = MidiMap::new();
        // Simulate a large map loaded from disk (> MAX_MIDI_MAPPINGS).
        for i in 0..70u8 {
            map.mappings.push(MidiMapping {
                cc: i,
                channel: Some(1),
                target: MidiTarget::InputGain,
                min: 0.0,
                max: 1.0,
            });
        }
        let len_before = map.mappings.len();
        assert!(len_before > MAX_MIDI_MAPPINGS);

        // Matching an existing cc/channel must not delete it before refusing.
        map.begin_learn(MidiTarget::OutputGain);
        assert!(map.on_cc(5, 1, 0).is_none());
        assert_eq!(map.mappings.len(), len_before);
        assert!(map.mappings.iter().any(|m| m.cc == 5));
        assert!(map
            .mappings
            .iter()
            .all(|m| m.target == MidiTarget::InputGain));
        assert!(map.learn_target.is_some());
    }

    #[test]
    fn on_cc_refuses_learn_when_buffer_is_full() {
        let mut map = MidiMap::new();
        let capacity = map.mappings.capacity();
        for i in 0..capacity {
            map.begin_learn(MidiTarget::InputGain);
            assert!(map.on_cc(i as u8, 0, 0).is_some());
        }
        assert_eq!(map.mappings.len(), capacity);

        // A CC that does not match any existing mapping cannot free a slot.
        map.begin_learn(MidiTarget::OutputGain);
        assert!(map.on_cc(120, 0, 0).is_none());
        assert_eq!(map.mappings.len(), capacity);
        assert_eq!(map.mappings.capacity(), capacity);
        assert!(map.learn_target.is_some());
    }
}
