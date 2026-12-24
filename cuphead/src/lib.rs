extern crate helpers;
mod enums;
mod memory;
mod scenes;
mod settings;
mod util;

use crate::enums::{LevelType, Levels, Mode};
use crate::memory::Memory;
use crate::scenes::Scene;
use crate::settings::Settings;
use crate::util::format_seconds;
use asr::future::retry;
use asr::game_engine::unity::mono::Module;
use asr::game_engine::unity::scene_manager::SceneManager;
use asr::settings::Gui;
use asr::timer::{
    pause_game_time, reset, resume_game_time, set_game_time, set_variable, split, start, state,
    TimerState,
};
use asr::{future::next_tick, print_message, Process};
use helpers::error::SimpleError;
use helpers::watchers::unity::UnityImage;
use std::error::Error;
use std::rc::Rc;
use std::time::Duration;
use std::time::Instant;

asr::async_main!(stable);

const PROCESS_NAMES: [&str; 2] = [
    // Windows
    "Cuphead.exe",
    // Mac
    "Cuphead",
];

const STAR_SKIP_TIME_FIRST: Duration = Duration::from_millis(100);
const STAR_SKIP_TIME_SECOND: Duration = Duration::from_millis(600);
const STAR_SKIP_TIME_THIRD: Duration = Duration::from_millis(1100);

#[derive(Default)]
struct MeasuredState {
    last_seen_scene: Scene,
    level_updated_lsd: bool,
    lsd_time: f32,
    difficulty_ticker_start_time: Option<Instant>,
    difficulty_ticker_end_time: Option<Instant>,
    star_skip_counter: i32,
    star_skip_counter_decimal: i32,
}

async fn main() {
    std::panic::set_hook(Box::new(|panic_info| {
        print_message(&panic_info.to_string());
    }));

    print_message("Hello, World!");

    let mut settings = Settings::register();
    settings.update();

    loop {
        let process = retry(|| PROCESS_NAMES.iter().find_map(|name| Process::attach(name))).await;

        process
            .until_closes(async {
                let res = on_attach(&process, &mut settings).await;
                if let Err(err) = res {
                    print_message(&format!("error occuring on_attach: {}", err));
                } else {
                    print_message("detached from process");
                }
            })
            .await;
        next_tick().await;
    }
}

struct Cuphead<'a> {
    memory: Memory<'a>,
    measured_state: MeasuredState,
}

async fn on_attach(process: &Process, settings: &mut Settings) -> Result<(), Box<dyn Error>> {
    let mut cuphead =
        helpers::try_load::wait_try_load_millis(|| try_load(process), Duration::from_millis(500))
            .await;

    next_tick().await;

    while process.is_open() {
        settings.update();

        next_tick().await;

        cuphead.memory.invalidate();

        if let Err(_err) = tick(&mut cuphead, settings).await {
            // print_message(&format!("tick failed: {err}"));
        }
    }

    Ok(())
}

async fn try_load<'a>(process: &'a Process) -> Result<Cuphead<'a>, Box<dyn Error>> {
    print_message("  => loading module");
    let module =
        Module::attach_auto_detect(process).ok_or(SimpleError::from("mono module not found"))?;
    let module = Rc::new(module);
    print_message(&format!(
        "  => module loaded (detected {:?}, {:?}), loading image",
        module.get_version(),
        module.get_pointer_size()
    ));
    next_tick().await;

    let image = module
        .get_default_image(process)
        .ok_or(SimpleError::from("default image not found"))?;
    let unity = UnityImage::new(process, module, image);
    print_message("  => default image loaded, loading scene manager");

    let sm = SceneManager::attach(process)
        .ok_or(SimpleError::from("failed to attach to asr scene manager"))?;
    let sm = Rc::new(sm);
    print_message("  => scene manager loaded, loading pointer paths");

    let memory = Memory::new(unity, sm.clone())?;
    print_message("  => pointer paths loaded");

    Ok(Cuphead {
        memory,
        measured_state: MeasuredState::default(),
    })
}

fn split_log(condition: bool, string: &str) -> bool {
    if condition {
        print_message(&format!("split complete: {string}"));
    }

    condition
}

async fn tick<'a>(
    cuphead: &mut Cuphead<'a>,
    settings: &mut Settings,
) -> Result<(), Box<dyn Error>> {
    let memory = &cuphead.memory;
    let measured_state = &mut cuphead.measured_state;
    let scene = memory.scene.current()?;
    let previous_scene = memory.scene.old().unwrap_or_default();

    if memory.scene.changed()? {
        measured_state.last_seen_scene = previous_scene.clone();
    };

    if memory.lsd_time.changed()? && memory.lsd_time.current()? != 0f32 {
        measured_state.lsd_time = memory.lsd_time.current()?;
        measured_state.level_updated_lsd = true
    }

    let level_is_resetting = if memory.level_is_dice.current()? {
        memory.kd_spaces_moved.current()? == 0
            && memory.is_loading()?
            && memory.done_loading.old().is_some_and(|l| !l)
    } else {
        memory.level_time.old().is_some_and(|t| t > 0f32) && memory.level_time.current()? == 0f32
    };

    if level_is_resetting {
        measured_state.lsd_time = 0f32;
        measured_state.level_updated_lsd = false;
    }

    if memory.level.changed()? {
        measured_state.level_updated_lsd = false;
    }

    let time = if measured_state.level_updated_lsd {
        measured_state.lsd_time
    } else {
        memory.level_time.current()? + measured_state.lsd_time
    };

    let mut is_run_in_progress: bool = false;
    if state() == TimerState::Running && scene == Scene::Scoreboard {
        monitor_star_skip(memory, measured_state)?;
    }
    if state() != TimerState::NotRunning && state() != TimerState::Unknown {
        is_run_in_progress = true;
    }

    let counter_raw = &format!("{}", measured_state.star_skip_counter);
    let counter = if settings.display_star_skip_counter_as_decimal {
        &format!(
            "{}",
            f32::trunc((measured_state.star_skip_counter_decimal as f32 / 6.0) * 100.0) / 100.0
        )
    } else {
        counter_raw
    };

    // For users to use directly - key matters
    set_variable("Level Time", &format_seconds(time));
    set_variable("Star Skip Counter", counter);

    // For run recap component - key matters
    // Future improvement - make these a setting so we save extra performance?
    set_variable("scene name", &scene.to_string());
    set_variable("loading", &format!("{:?}", !memory.done_loading.current()?));
    set_variable(
        "difficulty",
        &format!("{:?}", memory.level_difficulty.current()?),
    );
    set_variable("scoring time", &format!("{}", memory.lsd_time.current()?));
    set_variable("parries", &format!("{}", memory.lsd_parries.current()?));
    set_variable(
        "super meter",
        &format!("{}", memory.lsd_super_meter.current()?),
    );
    set_variable("coins", &format!("{}", memory.lsd_coins.current()?));
    set_variable("hits", &format!("{}", memory.lsd_hits.current()?));
    set_variable(
        "use coins instead of super meter",
        &format!("{}", memory.lsd_use_coins_instead.current()?),
    );
    set_variable("star skip counter raw", counter_raw);
    set_variable("is run in progress", &format!("{}", is_run_in_progress));

    // For debugging
    #[cfg(debug_assertions)]
    {
        set_variable("previous scene", &previous_scene.to_string());
        set_variable(
            "last seen scene",
            &measured_state.last_seen_scene.to_string(),
        );
        set_variable("insta", &format!("{}", memory.insta.current()?));
        set_variable("in game", &format!("{}", memory.in_game.current()?));
        set_variable("current level", &format!("{:?}", memory.level.current()?));
        set_variable(
            "level ending",
            &format!("{}", memory.level_ending.current()?),
        );
        set_variable("level won", &format!("{}", memory.level_won.current()?));
        set_variable(
            "level time (raw)",
            &format!(
                "{}",
                f32::trunc(memory.level_time.current()? * 100.0) / 100.0
            ),
        );
        set_variable(
            "level time (ind)",
            &format!("{:.2}", memory.level_time.current()?),
        );
        set_variable(
            "kd spaces moved",
            &format!("{}", memory.kd_spaces_moved.current()?),
        );
        set_variable(
            "is dice palace",
            &format!("{}", memory.level_is_dice.current()?),
        );
        set_variable(
            "is dice palace main",
            &format!("{}", memory.level_is_dice_main.current()?),
        );
        set_variable(
            "devil bad ending active",
            &format!("{:?}", memory.devil_bad_ending_active.current()?),
        );
        set_variable(
            "difficulty ticker started counting",
            &format!("{:?}", memory.difficulty_ticker_started_counting.current()?),
        );
        set_variable(
            "difficulty ticker finished counting",
            &format!(
                "{:?}",
                memory.difficulty_ticker_finished_counting.current()?
            ),
        );
        set_variable(
            "lsd time better",
            &format!("{:.2}", measured_state.lsd_time),
        );

        set_variable(
            "level_updated_lsd",
            &format!("{}", measured_state.level_updated_lsd),
        );
    }

    if state() == TimerState::NotRunning {
        measured_state.star_skip_counter = 0;
        measured_state.star_skip_counter_decimal = 0;

        let should_start =
            // Normal full game
            (scene == Scene::CutsceneIntro && memory.in_game.current()?
                // just started loading
                && memory.is_loading()?
                && memory.was_loading())
            // ILs
            || (settings.individual_level_mode
                && memory.level_time.old().is_some_and(|t| t == 0f32)
                && memory.level_time.current()? > 0f32
                && (!memory.level_is_dice.current()? || memory.lsd_time.current()? == 0f32))
            // Isle enters + NG+
            || (settings.start_isle_enter
                // just finished loading
                && !memory.is_loading()?
                && memory.was_loading()
                && scene
                    .isle_start_on_scene_transition_from()
                    .is_some_and(|scenes| scenes.contains(&measured_state.last_seen_scene)));

        if should_start {
            set_variable("is run in progress", &format!("{}", true));
            pause_game_time();
            start();
        }
    }

    if state() == TimerState::Running {
        if memory.done_loading.changed()? {
            print_message("  => done loading changed");
        }

        if settings.individual_level_mode {
            pause_game_time();
            set_game_time(asr::time::Duration::seconds_f32(time));
        } else if memory.is_loading()? {
            pause_game_time();
        } else {
            resume_game_time();
        }

        let level = memory.level.current()?;
        let should_split = if scene == Scene::CutsceneKingDice {
            // we do this first because the level is whatever the previous level was (usually Train)
            // so none of the level-specific logic makes sense
            split_log(
                settings.split_kd_contract_cutscene && previous_scene != Scene::CutsceneKingDice,
                "king dice contract",
            )
        } else if scene == Scene::CutsceneDevil {
            split_log(
                settings.split_devil_deal
                    && memory.devil_bad_ending_active.changed()?
                    && memory.devil_bad_ending_active.current()?,
                "accepted devil deal",
            )
        } else if settings
            .split_level_complete
            .should_split_on_knockout(level)
            || settings.individual_level_mode
        {
            // split on knockout setting
            if let Some((from_scene, target_scenes)) = level.split_on_scene_transition_to() {
                // split if the level transitions out to another specific scene (e.g. tutorial)
                split_log(
                    level.is_split_enabled(settings)
                        && memory.scene.changed()?
                        && previous_scene == from_scene
                        && target_scenes.contains(&scene),
                    &format!("scene change ({} -> {})", from_scene, &scene),
                )
            } else {
                // split on boss knockout
                split_log(
                    level.is_split_enabled(settings)
                        && memory.level_won.current()?
                        && memory.level_won.old().is_some_and(|w| !w)
                        && (!settings.split_highest_grade
                            || level.get_type().is_highest_grade(
                                memory.level_grade.current()?,
                                memory.level_difficulty.current()?,
                            )),
                    &format!("knockout ({:?})", level),
                )
            }
        } else {
            // split after scoreboard
            // split when we start loading, this gives cleaner splits (segment timer is at 0.00 in
            // the loading screen)
            if let Some((from_scene, target_scenes)) = level.split_on_scene_transition_to() {
                // split if the level transitions out to another specific scene (e.g. tutorial)
                split_log(
                    level.is_split_enabled(settings)
                        && memory.done_loading.changed()?
                        && memory.is_loading()?
                        && measured_state.last_seen_scene == from_scene
                        && target_scenes.contains(&scene),
                    &format!("scene change on fadeout ({} -> {})", from_scene, scene),
                )
            } else if let Some((from_scene, target_scenes)) =
                level.split_on_won_scene_transition_to()
            {
                // similar level transition setting, but for levels that only need splitting if the level has been won (and not if exiting to map early)
                split_log(
                    level.is_split_enabled(settings)
                        && memory.done_loading.changed()?
                        && memory.is_loading()?
                        && memory.level_won.current()?
                        && measured_state.last_seen_scene == from_scene
                        && target_scenes.contains(&scene),
                    &format!(
                        "scene change on fadeout for a won level ({} -> {})",
                        from_scene, scene
                    ),
                )
            } else {
                split_log(
                    level.is_split_enabled(settings)
                        && memory.done_loading.changed()?
                        && memory.is_loading()?
                        && measured_state.last_seen_scene == Scene::Scoreboard
                        && (!settings.split_highest_grade
                            || level.get_type().is_highest_grade(
                                memory.level_grade.current()?,
                                memory.level_difficulty.current()?,
                            )),
                    &format!("after scoreboard ({:?})", level),
                )
            }
        };

        if should_split {
            split();
        }

        if (scene == Scene::TitleScreen || scene == Scene::SlotSelect) && settings.auto_reset
            || settings.individual_level_mode && level_is_resetting
        {
            reset();
        }
    }

    Ok(())
}

fn monitor_star_skip(
    memory: &Memory,
    measured_state: &mut MeasuredState,
) -> Result<(), Box<dyn Error>> {
    let difficulty_ticker_started_counting = memory.difficulty_ticker_started_counting.current()?;
    let difficulty_ticker_finished_counting =
        memory.difficulty_ticker_finished_counting.current()?;
    if !difficulty_ticker_started_counting {
        measured_state.difficulty_ticker_start_time = None;
        measured_state.difficulty_ticker_end_time = None;
        return Ok(());
    }

    let start = match measured_state.difficulty_ticker_start_time {
        Some(time) => time,
        None => Instant::now(),
    };
    measured_state.difficulty_ticker_start_time = Some(start);
    if !difficulty_ticker_finished_counting || measured_state.difficulty_ticker_end_time.is_some() {
        return Ok(());
    }

    let end = Instant::now();
    measured_state.difficulty_ticker_end_time = Some(end);

    let diff: Duration = end.duration_since(start);

    let (increase_counter, increase_decimal_counter) = star_skip_increments(
        memory.level.current()?,
        memory.level_difficulty.current()?,
        diff,
    );

    measured_state.star_skip_counter += increase_counter;
    measured_state.star_skip_counter_decimal += increase_decimal_counter;

    Ok(())
}

fn star_skip_increments(level: Levels, difficulty: Mode, diff: Duration) -> (i32, i32) {
    let difficulty = if difficulty != Mode::Unknown && level.get_type() == LevelType::Platformer {
        Mode::Normal
    } else {
        difficulty
    };

    // (absolute number of stars skipped, decimal counter increment in sixths)
    match difficulty {
        // simple - one skipped star is a full skip
        Mode::Easy if diff < STAR_SKIP_TIME_FIRST => (1, 6),
        // regular - two skipped stars is a full skip, one is a half skip
        Mode::Normal if diff < STAR_SKIP_TIME_FIRST => (2, 6),
        Mode::Normal if diff < STAR_SKIP_TIME_SECOND => (1, 3),
        // expert - each skipped star saves half a second
        Mode::Hard if diff < STAR_SKIP_TIME_FIRST => (3, 9),
        Mode::Hard if diff < STAR_SKIP_TIME_SECOND => (2, 6),
        Mode::Hard if diff < STAR_SKIP_TIME_THIRD => (1, 3),
        // did not skip stars so don't increase counter
        _ => (0, 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn star_skip_counts_follow_difficulty_and_timing() {
        let cases = [
            (Mode::Easy, 0, (1, 6)),
            (Mode::Easy, 100, (0, 0)),
            (Mode::Normal, 0, (2, 6)),
            (Mode::Normal, 100, (1, 3)),
            (Mode::Normal, 600, (0, 0)),
            (Mode::Hard, 0, (3, 9)),
            (Mode::Hard, 100, (2, 6)),
            (Mode::Hard, 600, (1, 3)),
            (Mode::Hard, 1100, (0, 0)),
            (Mode::Unknown, 0, (0, 0)),
        ];
        for (difficulty, millis, expected) in cases {
            assert_eq!(
                star_skip_increments(Levels::Veggies, difficulty, Duration::from_millis(millis)),
                expected
            );
        }
    }

    #[test]
    fn run_and_gun_always_has_two_stars() {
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
                for (millis, expected) in [(0, (2, 6)), (100, (1, 3)), (600, (0, 0))] {
                    assert_eq!(
                        star_skip_increments(level, difficulty, Duration::from_millis(millis)),
                        expected
                    );
                }
            }
            assert_eq!(
                star_skip_increments(level, Mode::Unknown, Duration::ZERO),
                (0, 0)
            );
        }
    }
}
