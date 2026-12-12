// A finite synthetic 100 ms utterance, distinguishable from startup silence.
// It is sent exactly once through the pinned host's capture backend, not
// inferred from FIFO consumption. The socket observer matches its full sign
// sequence after the host's microphone gain, including cross-frame tails.
#[must_use]
pub fn fixture() -> Vec<u8> {
    let mut state = 0x1234_5678_u32;
    (0..1600)
        .flat_map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (if state & 1 == 0 { 1200_i16 } else { -1200_i16 }).to_le_bytes()
        })
        .collect()
}
