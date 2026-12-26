/// Коэффициент автояркости для часов и кольца светодиодов: логарифмическая кривая с гаммой 2
/// (темнота ~0.02, 10 lx ~0.17, 50 lx ~0.41, >= 500 lx — 1.0), 25-й процентиль по скользящему
/// окну и задержка подтверждения (debounce), чтобы вспышки телевизора в тёмной комнате не дёргали
/// яркость.
#[derive(Clone, Debug)]
pub struct AmbientDimmer {
    buf: [f32; WINDOW],
    len: usize,
    head: usize,
    out: f32,
    /// Подряд идущие замеры за пределами гистерезиса: > 0 вверх, < 0 вниз, 0 в зоне.
    pending: i8,
}

/// 8 замеров × 2 с = 16 с: короткие яркие сцены не поднимают 25-й процентиль.
const WINDOW: usize = 8;
const HYSTERESIS: f32 = 0.03;
/// 2 замера × 2 с = 4 с стабильного выхода за гистерезис до смены целевого уровня.
const DEBOUNCE: i8 = 2;

impl Default for AmbientDimmer {
    fn default() -> Self {
        Self::new()
    }
}

impl AmbientDimmer {
    pub fn new() -> Self {
        Self {
            buf: [1.0; WINDOW],
            len: 0,
            head: 0,
            out: 1.0,
            pending: 0,
        }
    }

    /// Передаёт очередной замер освещённости (раз в ~2 с); true, если `factor()` изменился.
    pub fn update(&mut self, lux: f32) -> bool {
        let a = ((1.0 + lux.max(0.0)).log10() / 501f32.log10()).min(1.0);
        // Гамма 2 сжимает нижнюю часть шкалы (отсветы экрана при 5–15 lx не дают 40% яркости).
        let target = 0.02 + 0.98 * a * a;

        self.buf[self.head] = target;
        self.head = (self.head + 1) % WINDOW;
        if self.len == 0 {
            self.len = 1;
            self.out = target;
            return true;
        }
        if self.len < WINDOW {
            self.len += 1;
        }

        let goal = self.percentile25();
        let diff = goal - self.out;
        if diff.abs() <= HYSTERESIS {
            self.pending = 0;
            return false;
        }
        if diff > 0.0 {
            self.pending = if self.pending > 0 {
                self.pending.saturating_add(1)
            } else {
                1
            };
        } else {
            self.pending = if self.pending < 0 {
                self.pending.saturating_sub(1)
            } else {
                -1
            };
        }
        if self.pending.abs() < DEBOUNCE {
            return false;
        }

        self.out = goal;
        self.pending = 0;
        true
    }

    /// 25-й процентиль текущих замеров окна (фоновый уровень комнаты, невосприимчивый к вспышкам).
    fn percentile25(&self) -> f32 {
        let mut sorted = self.buf;
        let slice = &mut sorted[..self.len];
        slice.sort_unstable_by(f32::total_cmp);
        slice[self.len / 4]
    }

    /// 1 until the first reading.
    pub fn factor(&self) -> f32 {
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn first_reading_applies_at_once() {
        let mut d = AmbientDimmer::new();
        assert_eq!(d.factor(), 1.0);
        assert!(d.update(0.0));
        assert!(close(d.factor(), 0.02));

        let mut d = AmbientDimmer::new();
        assert!(d.update(1000.0));
        assert!(close(d.factor(), 1.0));
        // Negative readings count as darkness.
        let mut d = AmbientDimmer::new();
        assert!(d.update(-5.0));
        assert!(close(d.factor(), 0.02));
    }

    #[test]
    fn tv_flashes_in_dark_room_do_not_change_level() {
        let mut d = AmbientDimmer::new();
        // Устоявшаяся темнота.
        for _ in 0..WINDOW {
            d.update(0.0);
        }
        assert!(close(d.factor(), 0.02));

        // Динамичные сцены ТВ: серии ярких вспышек до 30 lx, прерываемые тёмными кадрами.
        let pattern = [15.0, 30.0, 0.2, 25.0, 10.0, 0.0, 30.0, 0.3];
        for _ in 0..5 {
            for &lux in &pattern {
                assert!(!d.update(lux), "unexpected change at lux={lux}");
                assert!(close(d.factor(), 0.02));
            }
        }
    }

    #[test]
    fn steady_light_waits_for_debounce_then_updates() {
        let mut d = AmbientDimmer::new();
        for _ in 0..WINDOW {
            d.update(0.0);
        }
        assert!(close(d.factor(), 0.02));

        // Включили свет (500 lx -> 1.0): 25-й процентиль поднимется после 6 замеров,
        // затем debounce (2 замера) — на 7-м замере целевой уровень обновляется до 1.0.
        let mut first_change = None;
        for step in 1..=15 {
            if d.update(500.0) {
                first_change = Some(step);
                break;
            }
        }
        assert_eq!(first_change, Some(7));
        assert!(close(d.factor(), 1.0));
        assert!(!d.update(500.0));
    }

    #[test]
    fn turning_off_light_waits_for_debounce_then_dims() {
        let mut d = AmbientDimmer::new();
        for _ in 0..WINDOW {
            d.update(500.0);
        }
        assert!(close(d.factor(), 1.0));

        // Выключили свет (0 lx): 25-й процентиль падает на 3-м замере,
        // debounce 2 замера -> обновление на 4-м замере.
        for _ in 0..3 {
            assert!(!d.update(0.0));
        }
        assert!(d.update(0.0));
        assert!(close(d.factor(), 0.02));
        assert!(!d.update(0.0));
    }

    #[test]
    fn hysteresis_holds_small_changes() {
        let mut d = AmbientDimmer::new();
        d.update(0.0);
        // 0.1 lx даёт target ~0.035 — в пределах HYSTERESIS = 0.03 от 0.02.
        for _ in 0..20 {
            assert!(!d.update(0.1));
            assert!(close(d.factor(), 0.02));
        }
    }

    #[test]
    fn gamma2_curve_at_mid_lux() {
        let mut d = AmbientDimmer::new();
        d.update(10.0);
        // (log10(11) / log10(501))^2 * 0.98 + 0.02 ≈ 0.166
        assert!((d.factor() - 0.166).abs() < 0.005, "got {}", d.factor());

        let mut d = AmbientDimmer::new();
        d.update(50.0);
        // (log10(51) / log10(501))^2 * 0.98 + 0.02 ≈ 0.411
        assert!((d.factor() - 0.411).abs() < 0.005, "got {}", d.factor());
    }

    #[test]
    fn handles_non_finite_and_resets_pending_on_brief_spike() {
        let mut d = AmbientDimmer::new();
        assert!(d.update(f32::NAN));
        assert!(close(d.factor(), 0.02));
        let mut d = AmbientDimmer::new();
        assert!(d.update(f32::INFINITY));
        assert!(close(d.factor(), 1.0));

        // Выход за порог на один замер (pending = 1) сбрасывается при возврате в темноту.
        let mut d = AmbientDimmer::new();
        assert!(d.update(0.0));
        for _ in 0..3 {
            assert!(!d.update(500.0));
        }
        // На 3-м замере len = 4, sorted[1] = 1.0 (pending = 1); следующий 0.0 возвращает
        // sorted[1] к 0.02 и сбрасывает pending.
        assert!(!d.update(0.0));
        assert!(close(d.factor(), 0.02));
        assert!(!d.update(500.0));
        assert!(close(d.factor(), 0.02));
    }
}
