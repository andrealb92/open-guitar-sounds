//! Minimal UI localization for the plugin editor.
//!
//! The language is stored in the `ui_language` parameter so it is persisted with
//! the plugin state. Only the UI is localized: parameter ids, preset keys and
//! product names stay stable across languages.

/// Supported UI languages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    En,
    PtBr,
    Es,
}

impl Lang {
    /// Clamp the persisted integer to a supported language.
    ///
    /// `<= 0` is English (the default), `1` is Brazilian Portuguese and
    /// anything `>= 2` is Spanish.
    pub fn from_i32(v: i32) -> Self {
        if v <= 0 {
            Lang::En
        } else if v == 1 {
            Lang::PtBr
        } else {
            Lang::Es
        }
    }

    /// Display name of the language, as shown in the UI.
    pub fn name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::PtBr => "Português (Brasil)",
            Lang::Es => "Español",
        }
    }

    fn index(self) -> usize {
        match self {
            Lang::En => 0,
            Lang::PtBr => 1,
            Lang::Es => 2,
        }
    }
}

/// All UI strings. Each entry is `(key, [English, Portuguese (Brazil), Spanish])`.
///
/// This table is the single source of truth for both [`tr()`] and the tests, so a
/// key can never exist in one place without a translation in the other.
const STRINGS: &[(&str, [&str; 3])] = &[
    (
        "input_gain",
        ["Input Gain", "Ganho de Entrada", "Ganancia de Entrada"],
    ),
    (
        "output_gain",
        ["Output Gain", "Ganho de Saída", "Ganancia de Salida"],
    ),
    ("name_mode", ["Name Mode", "Modo de Nome", "Modo de Nombre"]),
    ("save", ["Save", "Salvar", "Guardar"]),
    ("load", ["Load", "Carregar", "Cargar"]),
    ("zoom_fit", ["Max", "Máx", "Máx"]),
    ("midi_target", ["MIDI Target", "Alvo MIDI", "Destino MIDI"]),
    ("learn", ["Learn", "Aprender", "Aprender"]),
    ("cancel", ["Cancel", "Cancelar", "Cancelar"]),
    (
        "learn_armed",
        [
            "MIDI learn armed: {target}. Move a CC controller",
            "MIDI learn armado: {target}. Mova um controlador CC",
            "MIDI learn armado: {target}. Mueva un controlador CC",
        ],
    ),
    (
        "learn_cancelled",
        [
            "MIDI learn cancelled.",
            "MIDI learn cancelado.",
            "MIDI learn cancelado.",
        ],
    ),
    (
        "learn_done",
        [
            "MIDI learn complete.",
            "MIDI learn concluído.",
            "MIDI learn completado.",
        ],
    ),
    (
        "ready",
        [
            "Ready. MIDI: CC60-66 bypass, CC20/21 gain, PC loads NN.ogsboard from the user presets folder.",
            "Pronto. MIDI: CC60-66 bypass, CC20/21 ganho, PC carrega NN.ogsboard da pasta de presets do usuário.",
            "Listo. MIDI: CC60-66 bypass, CC20/21 ganancia, PC carga NN.ogsboard de la carpeta de presets del usuario.",
        ],
    ),
    (
        "saved",
        ["Saved: {path}", "Salvo: {path}", "Guardado: {path}"],
    ),
    (
        "save_error",
        [
            "Error saving: {error}",
            "Erro ao salvar: {error}",
            "Error al guardar: {error}",
        ],
    ),
    (
        "loaded",
        ["Loaded: {path}", "Carregado: {path}", "Cargado: {path}"],
    ),
    (
        "load_error",
        [
            "Error loading: {error}",
            "Erro ao carregar: {error}",
            "Error al cargar: {error}",
        ],
    ),
    (
        "moved",
        [
            "Moved {name}: position {from} -> {to}",
            "Movido {name}: posição {from} -> {to}",
            "Movido {name}: posición {from} -> {to}",
        ],
    ),
    (
        "tagline",
        [
            "Virtual guitar pedalboard",
            "Pedaleira virtual de guitarra",
            "Pedalera virtual de guitarra",
        ],
    ),
    (
        "cab_description",
        [
            "IR loader / cab pedal",
            "Carregador de IR / pedal de gabinete",
            "Cargador de IR / pedal de caja",
        ],
    ),
    ("preset", ["Preset", "Preset", "Preset"]),
    ("names_generic", ["Generic", "Genérico", "Genérico"]),
    ("names_inspired", ["Inspired", "Inspirado", "Inspirado"]),
    ("names_both", ["Both", "Ambos", "Ambos"]),
    (
        "inspired_by",
        [
            "inspired by {model}",
            "inspirado em {model}",
            "inspirado en {model}",
        ],
    ),
    ("input_short", ["IN", "ENTR", "ENTR"]),
    ("output_short", ["OUT", "SAÍDA", "SALIDA"]),
    ("vibrato", ["Vibrato", "Vibrato", "Vibrato"]),
    ("hold", ["Hold", "Segurar", "Mantener"]),
    ("language", ["Language", "Idioma", "Idioma"]),
    (
        "language_changed",
        [
            "Language changed to {lang}",
            "Idioma alterado para {lang}",
            "Idioma cambiado a {lang}",
        ],
    ),
    (
        "help",
        [
            "MIDI: CC60-66 bypass, CC20/21 in-out gain, PC loads NN.ogsboard \
             from the user presets folder. Basic MIDI learn (In/Out) available.",
            "MIDI: CC60-66 bypass, CC20/21 ganho de entrada/saída, PC carrega \
             NN.ogsboard da pasta de presets do usuário. MIDI learn básico (In/Out) disponível.",
            "MIDI: CC60-66 bypass, CC20/21 ganancia de entrada/salida, PC carga \
             NN.ogsboard de la carpeta de presets del usuario. MIDI learn básico (In/Out) disponible.",
        ],
    ),
    ("bypass", ["Bypass", "Bypass", "Bypass"]),
    ("drive", ["Drive", "Drive", "Drive"]),
    ("tone", ["Tone", "Timbre", "Tono"]),
    ("level", ["Level", "Nível", "Nivel"]),
    ("dist", ["Dist", "Dist", "Dist"]),
    ("rate", ["Rate", "Taxa", "Velocidad"]),
    ("depth", ["Depth", "Profundidade", "Profundidad"]),
    ("speed", ["Speed", "Velocidade", "Velocidad"]),
    ("echo", ["Echo", "Eco", "Eco"]),
    ("intensity", ["Intensity", "Intensidade", "Intensidad"]),
    ("feedback", ["F.Back", "Retorno", "Retorno"]),
    ("e_level", ["E.Level", "Nível E.", "Nivel E."]),
    ("time", ["Time", "Tempo", "Tiempo"]),
    ("low", ["Low", "Grave", "Grave"]),
    ("mid", ["Mid", "Médio", "Medio"]),
    ("high", ["High", "Agudo", "Agudo"]),
    ("presence", ["Presence", "Presença", "Presencia"]),
    ("output", ["Output", "Saída", "Salida"]),
    // Test signal.
    ("test_short", ["TEST", "TESTE", "PRUEBA"]),
    ("play", ["Play", "Tocar", "Reproducir"]),
    ("stop", ["Stop", "Parar", "Detener"]),
    ("load_wav", ["Load WAV", "Abrir WAV", "Abrir WAV"]),
    (
        "pattern_clean_chords",
        ["Clean chords", "Acordes limpos", "Acordes limpios"],
    ),
    ("pattern_pop_strum", ["Pop strum", "Levada pop", "Rasgueo pop"]),
    ("pattern_funk", ["Funk 16ths", "Funk semicolcheia", "Funk semicorchea"]),
    (
        "pattern_palm_mute",
        ["Palm-mute rock", "Rock com abafado", "Rock con apagado"],
    ),
    (
        "pattern_arpeggio",
        ["Arpeggio ballad", "Balada dedilhada", "Balada arpegiada"],
    ),
    ("pattern_blues_lick", ["Blues lick", "Frase de blues", "Frase de blues"]),
    ("pattern_staccato", ["Staccato stabs", "Acordes curtos", "Acordes cortos"]),
    ("pattern_wav_file", ["File: {name}", "Arquivo: {name}", "Archivo: {name}"]),
    (
        "test_playing",
        [
            "Test signal on: {name}. It replaces the input.",
            "Sinal de teste ligado: {name}. Ele substitui a entrada.",
            "Señal de prueba activa: {name}. Reemplaza la entrada.",
        ],
    ),
    (
        "test_stopped",
        [
            "Test signal off: back to the live input.",
            "Sinal de teste desligado: de volta à entrada ao vivo.",
            "Señal de prueba apagada: vuelve la entrada en vivo.",
        ],
    ),
    (
        "wav_loaded",
        [
            "Test signal: {name} ({seconds} s), looping.",
            "Sinal de teste: {name} ({seconds} s), em loop.",
            "Señal de prueba: {name} ({seconds} s), en bucle.",
        ],
    ),
    (
        "wav_truncated",
        [
            "Test signal: {name}, first {seconds} s only, looping.",
            "Sinal de teste: {name}, só os primeiros {seconds} s, em loop.",
            "Señal de prueba: {name}, solo los primeros {seconds} s, en bucle.",
        ],
    ),
    (
        "wav_error_io",
        [
            "Could not open the WAV file.",
            "Não foi possível abrir o WAV.",
            "No se pudo abrir el WAV.",
        ],
    ),
    (
        "wav_error_header",
        [
            "Could not open the WAV file: invalid header.",
            "Não foi possível abrir o WAV: cabeçalho inválido.",
            "No se pudo abrir el WAV: cabecera inválida.",
        ],
    ),
    (
        "wav_error_bits",
        [
            "Could not open the WAV file: unsupported bit depth.",
            "Não foi possível abrir o WAV: resolução de bits não suportada.",
            "No se pudo abrir el WAV: profundidad de bits no admitida.",
        ],
    ),
    (
        "wav_error_empty",
        [
            "The WAV file has no audio.",
            "O arquivo WAV não tem áudio.",
            "El archivo WAV no tiene audio.",
        ],
    ),
    (
        "wav_error_too_large",
        [
            "The WAV file is too large to load.",
            "O arquivo WAV é grande demais para carregar.",
            "El archivo WAV es demasiado grande para cargarlo.",
        ],
    ),
    ("cables", ["Cable Routing", "Cabos", "Cableado"]),
    ("cables_tidy", ["Tidy", "Limpo", "Limpio"]),
    ("cables_studio", ["Top", "Topo", "Arriba"]),
    ("cables_off", ["Off", "Sem", "Sin"]),
    ("cable_black", ["Black", "Preto", "Negro"]),
    ("cable_tweed", ["Tweed", "Tweed", "Tweed"]),
    ("cable_red", ["Red", "Verm.", "Rojo"]),
    ("cable_blue", ["Blue", "Azul", "Azul"]),
    (
        "drag_hint",
        [
            "Drag ⋮⋮ on a pedal to reorder",
            "Arraste ⋮⋮ no pedal para reordenar",
            "Arrastra ⋮⋮ en un pedal para reordenar",
        ],
    ),
    ("reset_order", ["Reset", "Padrão", "Reiniciar"]),
    (
        "order_reset",
        [
            "Signal chain reset to default order.",
            "Ordem da cadeia restaurada ao padrão.",
            "Orden de la cadena restablecido.",
        ],
    ),
    (
        "psu_sub",
        ["Isolated Power", "Fonte Isolada", "Fuente Aislada"],
    ),
    ("dc_cables", ["9V Wires", "Cabos 9V", "Cables 9V"]),
    (
        "midi_hint",
        [
            "CC60-66 bypass · CC20/21 gain · PC preset",
            "CC60-66 bypass · CC20/21 ganho · PC preset",
            "CC60-66 bypass · CC20/21 ganancia · PC preset",
        ],
    ),
];

/// Translate a UI key into the given language.
///
/// Unknown keys fall back to the key itself, which makes missing translations
/// visible instead of silently rendering an empty label.
pub fn tr(lang: i32, key: &'static str) -> &'static str {
    match STRINGS.iter().find(|(candidate, _)| *candidate == key) {
        Some((_, strings)) => strings[Lang::from_i32(lang).index()],
        None => key,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Keys whose English, Portuguese (Brazil) and Spanish strings are
    /// intentionally identical: technical abbreviations and loanwords.
    const IDENTICAL_TO_EN: &[&str] = &[
        "preset",
        "bypass",
        "drive",
        "dist",
        "vibrato",
        "cable_tweed",
    ];

    #[test]
    fn every_key_is_translated_in_all_languages() {
        for (key, _) in STRINGS {
            for lang in 0..=2 {
                let translated = tr(lang, key);
                assert!(
                    !translated.is_empty(),
                    "empty translation for {key} in language {lang}"
                );
                assert_ne!(
                    translated, *key,
                    "missing translation for {key} in language {lang}"
                );
            }

            // A Portuguese or Spanish column copied from English would still pass
            // the checks above, so compare both against the English string.
            let en = tr(0, key);
            for lang in [1, 2] {
                let translated = tr(lang, key);
                assert!(
                    !translated.is_empty(),
                    "empty translation for {key} in language {lang}"
                );
                if !IDENTICAL_TO_EN.contains(key) {
                    assert_ne!(
                        translated, en,
                        "missing translation for {key} in language {lang}"
                    );
                }
            }
        }
    }

    #[test]
    fn keys_are_unique() {
        let mut keys: Vec<&str> = STRINGS.iter().map(|(key, _)| *key).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), STRINGS.len(), "duplicate key in STRINGS");
    }

    #[test]
    fn from_i32_clamps_to_supported_languages() {
        assert_eq!(Lang::from_i32(-7), Lang::En);
        assert_eq!(Lang::from_i32(0), Lang::En);
        assert_eq!(Lang::from_i32(1), Lang::PtBr);
        assert_eq!(Lang::from_i32(2), Lang::Es);
        assert_eq!(Lang::from_i32(99), Lang::Es);
    }

    #[test]
    fn language_names_are_stable() {
        assert_eq!(Lang::En.name(), "English");
        assert_eq!(Lang::PtBr.name(), "Português (Brasil)");
        assert_eq!(Lang::Es.name(), "Español");
    }

    #[test]
    fn unknown_key_falls_back_to_the_key() {
        assert_eq!(tr(0, "not_a_real_key"), "not_a_real_key");
        assert_eq!(tr(2, "not_a_real_key"), "not_a_real_key");
    }
}
