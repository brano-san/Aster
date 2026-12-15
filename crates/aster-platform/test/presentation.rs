use super::*;
use aster_gfx::render::{Color, Rect};

fn scene() -> DrawList {
    let mut list = DrawList::default();
    for row in 0..120 {
        for col in 0..160 {
            list.rect(Rect::new(col as f32, row as f32, 1.0, 1.0), Color::rgb(1));
        }
    }
    list.terminals.push(0..list.instances.len());
    list
}

#[test]
fn unchanged_frame_skips_submission() {
    let mut frames = Frames::default();
    let mut list = scene();
    let mut calls = 0;
    for _ in 0..120 {
        submit(&mut frames, &list, (160,120), false, |_| {
            calls += 1;
            Ok::<_, ()>(true)
        }).unwrap();
    }
    eprintln!("submissions={calls} instance_bytes={}", calls * std::mem::size_of_val(&list.instances[..]));
    assert_eq!(calls, 1);
    for (force, uploads, width) in [(true,false,160), (false,true,160), (false,false,161)] {
        list.full_damage = uploads;
        submit(&mut frames, &list, (width,120), force, |dirty| {
            assert!(dirty.is_empty());
            calls += 1;
            Ok::<_, ()>(true)
        }).unwrap();
    }
    assert_eq!(calls, 4);
}

#[test]
fn failed_present_forces_full_repair_across_disjoint_rows() {
    for outcome in [Err(()), Ok(false)] {
        let mut frames = Frames::default();
        let mut list = scene();
        submit(&mut frames, &list, (160,120), false, |_| Ok::<_, ()>(true)).unwrap();
        list.instances[0].color = 7;
        let result = submit(&mut frames, &list, (160,120), false, |dirty| {
            assert_eq!(dirty.len(), 1);
            outcome
        });
        assert_eq!(result.is_err(), outcome.is_err());
        list.instances.last_mut().unwrap().color = 8;
        let mut repaired = false;
        submit(&mut frames, &list, (160,120), false, |dirty| {
            repaired = dirty.is_empty();
            Ok::<_, ()>(true)
        }).unwrap();
        assert!(repaired);
    }
}

#[test]
fn combined_surface_request_always_forces_present() {
    let now = std::time::Instant::now();
    for internal_first in [true,false] {
        let schedule = Schedule::default();
        let exposed = std::cell::Cell::new(false);
        if internal_first { schedule.request(now); }
        schedule.expose(&exposed);
        if !internal_first { schedule.request(now); }
        assert!(exposed.get());
        assert_eq!(schedule.due(now), !internal_first);
        schedule.request(now);
        schedule.pace(now);
        assert!(!schedule.due(now));
        assert!(schedule.due(now + std::time::Duration::from_millis(16)));
    }
}
