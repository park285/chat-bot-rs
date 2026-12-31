use super::*;

impl Engine {
    pub fn evaluate_with_work(&self, input: &str) -> (Evaluation, RegionWork) {
        self.evaluate_parts_with_work(&[input])
    }
}
