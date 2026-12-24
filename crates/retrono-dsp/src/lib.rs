use retrono_core::DspStage;

#[derive(Default)]
pub struct DspChain {
    stages: Vec<Box<dyn DspStage>>,
}

impl DspChain {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, stage: Box<dyn DspStage>) {
        self.stages.push(stage);
    }

    pub fn is_empty(&self) -> bool {
        self.stages.is_empty()
    }
}

impl DspStage for DspChain {
    fn name(&self) -> &str {
        "Retrono DSP Chain"
    }

    fn process(&mut self, samples: &mut [f64], channels: usize) {
        for stage in &mut self.stages {
            stage.process(samples, channels);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Gain(f64);

    impl DspStage for Gain {
        fn name(&self) -> &str {
            "Gain"
        }

        fn process(&mut self, samples: &mut [f64], _channels: usize) {
            for sample in samples {
                *sample *= self.0;
            }
        }
    }

    #[test]
    fn passthrough_and_stage_chain_work() {
        let mut chain = DspChain::new();
        let mut buf = [0.25, -0.5, 1.0, 0.0];
        chain.process(&mut buf, 2);
        assert_eq!(buf, [0.25, -0.5, 1.0, 0.0]);

        chain.push(Box::new(Gain(0.5)));
        chain.process(&mut buf, 2);
        assert_eq!(buf, [0.125, -0.25, 0.5, 0.0]);
    }
}
