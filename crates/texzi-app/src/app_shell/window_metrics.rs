pub(crate) const MIN_CLIENT_WIDTH: f32 = 335.0;
pub(crate) const MIN_CLIENT_HEIGHT: f32 = 240.0;
pub(super) const DEFAULT_SIDEBAR_WIDTH: f32 = 232.0;

const DRAWER_BELOW: f32 = 600.0;
const FULL_SIDEBAR_AT: f32 = 760.0;
const SIDEBAR_AT_BREAKPOINT: f32 = 196.0;
const DRAWER_TRAILING_GAP: f32 = 28.0;
const MAX_SIDEBAR_WIDTH: f32 = 560.0;

pub(super) fn sidebar_is_drawer(client_width: f32) -> bool {
    client_width < DRAWER_BELOW
}

pub(super) fn sidebar_width(client_width: f32, preferred_width: f32, drawer: bool) -> f32 {
    let limit = if drawer {
        client_width - DRAWER_TRAILING_GAP
    } else if client_width <= FULL_SIDEBAR_AT {
        let t = ((client_width - DRAWER_BELOW) / (FULL_SIDEBAR_AT - DRAWER_BELOW)).clamp(0.0, 1.0);
        SIDEBAR_AT_BREAKPOINT + t * (DEFAULT_SIDEBAR_WIDTH - SIDEBAR_AT_BREAKPOINT)
    } else {
        DEFAULT_SIDEBAR_WIDTH + client_width - FULL_SIDEBAR_AT
    };
    preferred_width.min(limit.clamp(0.0, MAX_SIDEBAR_WIDTH))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_is_inline_at_the_exact_design_breakpoint() {
        for (client, drawer, expected) in [
            (335.0, true, 232.0),
            (599.9, true, 232.0),
            (600.0, false, 196.0),
            (680.0, false, 214.0),
            (760.0, false, 232.0),
            (960.0, false, 232.0),
        ] {
            assert_eq!(sidebar_is_drawer(client), drawer);
            assert_eq!(
                sidebar_width(client, DEFAULT_SIDEBAR_WIDTH, drawer),
                expected
            );
        }
    }

    #[test]
    fn inline_width_recovers_the_users_preferred_width_after_growing() {
        assert_eq!(sidebar_width(1200.0, 360.0, false), 360.0);
        assert_eq!(sidebar_width(600.0, 360.0, false), 196.0);
        assert_eq!(sidebar_width(1200.0, 360.0, false), 360.0);
        assert_eq!(sidebar_width(600.0, 176.0, false), 176.0);
        assert_eq!(sidebar_width(MIN_CLIENT_WIDTH, 560.0, true), 307.0);
    }
}
