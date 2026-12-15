/// Collected timings in milliseconds.
#[derive(Default)]
pub struct Samples(pub Vec<f32>);

impl Samples {
    /// "n=.. p50=.. p95=.. max=.." or "n=0".
    pub fn summary(&self) -> String {
        let mut v = self.0.clone();
        if v.is_empty() {
            return "n=0".into();
        }
        v.sort_by(f32::total_cmp);
        let p = |q: f32| v[((v.len() - 1) as f32 * q).round() as usize];
        format!("n={} p50={:.2} p95={:.2} max={:.2} ms", v.len(), p(0.5), p(0.95), v[v.len() - 1])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles() {
        let s = Samples((1..=100).map(|i| i as f32).collect());
        assert_eq!(s.summary(), "n=100 p50=51.00 p95=95.00 max=100.00 ms");
        assert_eq!(Samples::default().summary(), "n=0");
    }
}
