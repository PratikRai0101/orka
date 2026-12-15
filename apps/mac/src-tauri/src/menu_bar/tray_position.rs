use tauri::{PhysicalPosition, PhysicalRect, PhysicalSize, Rect};

pub(super) fn position(
    anchor: Rect,
    work: &PhysicalRect<i32, u32>,
    panel: PhysicalSize<f64>,
    scale: f64,
) -> PhysicalPosition<f64> {
    let icon = anchor.position.to_physical::<f64>(scale);
    let icon_size = anchor.size.to_physical::<f64>(scale);
    let margin = 8.0 * scale;
    let left = f64::from(work.position.x);
    let top = f64::from(work.position.y);
    let right = left + f64::from(work.size.width);
    let bottom = top + f64::from(work.size.height);
    let x = icon.x + (icon_size.width - panel.width) / 2.0;
    let below = icon.y + icon_size.height + margin;
    let above = icon.y - panel.height - margin;
    let y = if below + panel.height <= bottom {
        below
    } else {
        above
    };

    PhysicalPosition::new(
        x.clamp(
            left + margin,
            (right - panel.width - margin).max(left + margin),
        ),
        y.clamp(
            top + margin,
            (bottom - panel.height - margin).max(top + margin),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_panel_opens_above_a_bottom_taskbar_after_resizing() {
        let work = PhysicalRect {
            position: (0, 0).into(),
            size: (1920, 1040).into(),
        };
        let anchor = Rect {
            position: PhysicalPosition::new(1860, 1048).into(),
            size: PhysicalSize::new(24, 24).into(),
        };
        for (height, y) in [(390.0, 638.0), (450.0, 578.0)] {
            assert_eq!(
                position(anchor, &work, PhysicalSize::new(540.0, height), 1.5),
                PhysicalPosition::new(1368.0, y)
            );
        }
    }

    #[test]
    fn windows_panel_opens_below_a_top_taskbar_on_a_secondary_monitor() {
        let work = PhysicalRect {
            position: (-1280, 40).into(),
            size: (1280, 760).into(),
        };
        let anchor = Rect {
            position: PhysicalPosition::new(-1250, 8).into(),
            size: PhysicalSize::new(24, 24).into(),
        };
        assert_eq!(
            position(anchor, &work, PhysicalSize::new(360.0, 260.0), 1.0),
            PhysicalPosition::new(-1272.0, 48.0)
        );
    }
}
