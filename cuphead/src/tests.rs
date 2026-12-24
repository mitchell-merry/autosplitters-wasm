use super::*;

#[test]
fn star_skip_counts_follow_difficulty_and_timing() {
    let cases = [
        (Mode::Easy, 0, 1),
        (Mode::Easy, 100, 0),
        (Mode::Normal, 0, 2),
        (Mode::Normal, 100, 1),
        (Mode::Normal, 600, 0),
        (Mode::Hard, 0, 3),
        (Mode::Hard, 100, 2),
        (Mode::Hard, 600, 1),
        (Mode::Hard, 1100, 0),
        (Mode::Unknown, 0, 0),
    ];
    for (difficulty, millis, expected) in cases {
        for legacy in [false, true] {
            assert_eq!(
                star_skip_increment(
                    Levels::Veggies,
                    difficulty,
                    legacy,
                    Duration::from_millis(millis)
                ),
                expected
            );
        }
    }
}

#[test]
fn run_and_gun_star_count_depends_on_version() {
    let levels = [
        Levels::Platforming_Level_1_1,
        Levels::Platforming_Level_1_2,
        Levels::Platforming_Level_2_1,
        Levels::Platforming_Level_2_2,
        Levels::Platforming_Level_3_1,
        Levels::Platforming_Level_3_2,
    ];
    for level in levels {
        for difficulty in [Mode::Easy, Mode::Normal, Mode::Hard] {
            for (legacy, millis, expected) in [
                (false, 0, 2),
                (false, 100, 1),
                (false, 600, 0),
                (true, 0, 3),
                (true, 100, 2),
                (true, 600, 1),
                (true, 1100, 0),
            ] {
                assert_eq!(
                    star_skip_increment(level, difficulty, legacy, Duration::from_millis(millis)),
                    expected
                );
            }
        }
        for legacy in [false, true] {
            assert_eq!(
                star_skip_increment(level, Mode::Unknown, legacy, Duration::ZERO),
                0
            );
        }
    }
}

#[test]
fn star_skip_display_uses_one_counter() {
    for (count, decimal) in [(0, "0"), (1, "0.5"), (2, "1"), (3, "1.5"), (5, "2.5")] {
        assert_eq!(format_star_skip_counter(count, true), decimal);
        assert_eq!(format_star_skip_counter(count, false), count.to_string());
    }
}
