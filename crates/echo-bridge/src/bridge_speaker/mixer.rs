pub(super) const SAMPLES: usize = 480;
pub(super) type Frame = [i16; SAMPLES];

#[derive(Default)]
pub(super) struct Mixer;

impl Mixer {
    pub(super) fn add_clip(&mut self, _: &[i16], _: f32) {}

    pub(super) fn next_frame(&mut self, reply: Option<&Frame>) -> Frame {
        reply.copied().unwrap_or([0; SAMPLES])
    }
}
