//! Morse timing for the demo's CW signals.

const TABLE: &[(char, &str)] = &[
    ('A', ".-"),
    ('B', "-..."),
    ('C', "-.-."),
    ('D', "-.."),
    ('E', "."),
    ('F', "..-."),
    ('G', "--."),
    ('H', "...."),
    ('I', ".."),
    ('J', ".---"),
    ('K', "-.-"),
    ('L', ".-.."),
    ('M', "--"),
    ('N', "-."),
    ('O', "---"),
    ('P', ".--."),
    ('Q', "--.-"),
    ('R', ".-."),
    ('S', "..."),
    ('T', "-"),
    ('U', "..-"),
    ('V', "...-"),
    ('W', ".--"),
    ('X', "-..-"),
    ('Y', "-.--"),
    ('Z', "--.."),
    ('0', "-----"),
    ('1', ".----"),
    ('2', "..---"),
    ('3', "...--"),
    ('4', "....-"),
    ('5', "....."),
    ('6', "-...."),
    ('7', "--..."),
    ('8', "---.."),
    ('9', "----."),
    ('/', "-..-."),
    ('?', "..--.."),
    ('=', "-...-"),
    ('.', ".-.-.-"),
    (',', "--..--"),
    ('+', ".-.-."),
    ('-', "-....-"),
];

/// The character a dot-dash pattern stands for.
pub fn decode(symbol: &str) -> Option<char> {
    TABLE.iter().find(|(_, code)| *code == symbol).map(|(c, _)| *c)
}

/// The dot-dash pattern of a character.
pub fn code(c: char) -> Option<&'static str> {
    TABLE.iter().find(|(k, _)| *k == c.to_ascii_uppercase()).map(|(_, code)| *code)
}

/// The key state of each Morse unit (one dot length) for `text`, PARIS timing, followed by a
/// pause of `tail` units before it repeats.
pub fn key_units(text: &str, tail: usize) -> Vec<bool> {
    let mut out = Vec::new();
    for (wi, word) in text.to_uppercase().split_whitespace().enumerate() {
        if wi > 0 {
            out.extend(std::iter::repeat_n(false, 7));
        }
        for (ci, ch) in word.chars().enumerate() {
            let Some((_, code)) = TABLE.iter().find(|(c, _)| *c == ch) else { continue };
            if ci > 0 {
                out.extend(std::iter::repeat_n(false, 3));
            }
            for (ei, e) in code.chars().enumerate() {
                if ei > 0 {
                    out.push(false);
                }
                out.extend(std::iter::repeat_n(true, if e == '.' { 1 } else { 3 }));
            }
        }
    }
    out.extend(std::iter::repeat_n(false, tail));
    out
}

/// The length of one dot at `wpm` words per minute (PARIS).
pub fn dot_seconds(wpm: f64) -> f64 {
    1.2 / wpm
}

#[cfg(test)]
mod tests {
    #[test]
    fn paris_is_fifty_units() {
        // PARIS plus the 7-unit word gap is the standard 50 units.
        assert_eq!(super::key_units("PARIS", 7).len(), 50);
    }
}
