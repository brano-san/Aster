use super::*;
use crate::render::Rect;

#[path = "../../aster-vt/test/random.rs"]
mod random;

#[test]
fn adjacent_rows_merge_and_nine_separate_regions_use_one_bounding_rect() {
    fn scene(spacing: f32, color: Color) -> DrawList {
        let mut list = DrawList::default();
        for row in 0..9 { list.rect(Rect::new(0.0,spacing*row as f32,20.0,8.0),color); }
        list.terminals.push(0..9);
        list
    }
    for spacing in [8.0,10.0] {
        let mut frames = Frames::default();
        assert!(frames.changes(&scene(spacing,Color::rgb(1)),(100,100)).is_empty());
        assert_eq!(frames.changes(&scene(spacing,Color::rgb(2)),(100,100)),[Bounds { x:0,y:0,right:20,bottom:8 + 8*spacing as i32 }]);
    }
}

#[test]
fn changed_chrome_or_geometry_requests_a_full_presentation() {
    let mut frames = Frames::default();
    let mut list = DrawList::default();
    list.rect(Rect::new(0.0,0.0,50.0,8.0),Color::rgb(4));
    list.rect(Rect::new(0.0,8.0,50.0,8.0),Color::rgb(5));
    list.terminals.push(1..2);
    frames.changes(&list,(100,100));
    list.instances[0].color = 7;
    list.instances[1].color = 8;
    assert!(frames.changes(&list,(100,100)).is_empty());
    list.full_damage = true;
    list.instances[1].color = 10;
    assert!(frames.changes(&list,(100,100)).is_empty());
}

#[test]
fn unchanged_ranges_do_not_copy_the_previous_frame_again() {
    let mut list = DrawList::default();
    let mut frames = Frames::default();
    for x in 0..19200 { list.rect(Rect::new((x % 120) as f32,0.0,1.0,1.0),Color::rgb(7)); }
    list.terminals.push(0..9600);
    list.terminals.push(9600..19200);
    frames.changes(&list,(120,400));
    assert_eq!(frames.copied, 19200);
    list.instances[10200].color = 11;
    frames.changes(&list,(120,400));
    assert_eq!(frames.copied,1);
    assert_eq!(frames.previous,list.instances);
    frames.changes(&list,(120,400));
    assert_eq!(frames.copied,0);
    list.terminals[0].end -= 1;
    list.instances[9599].color = 5;
    assert!(frames.changes(&list,(120,400)).is_empty());
    assert_eq!(frames.previous,list.instances);
}

#[test]
fn reduced_frame_load_releases_both_large_buffers_after_a_grace_period() {
    let mut list = DrawList::default();
    let mut frames = Frames::default();
    let draw = |list: &mut DrawList, frames: &mut Frames, n: usize| {
        list.reset(Color::default());
        list.instances.resize(n, crate::render::Instance::default());
        list.terminals.push(0..n);
        frames.changes(list,(100,100));
    };
    draw(&mut list,&mut frames,262144);
    for _ in 0..4 {
        draw(&mut list,&mut frames,4096);
        draw(&mut list,&mut frames,262144);
    }
    let bytes = |list: &DrawList, frames: &Frames| (list.instances.capacity() + frames.previous.capacity()) * std::mem::size_of::<Instance>();
    assert_eq!(bytes(&list,&frames), 32*1024*1024);
    for _ in 0..300 { draw(&mut list,&mut frames,4096); }
    assert!(bytes(&list,&frames) <= 2*1024*1024, "{}", bytes(&list,&frames));
}

#[test]
fn round1_damage_mixed_frame_copies_each_instance_only_once() {
    for gap in [0,1] {
        let mut frames = Frames::default();
        let mut list = DrawList::default();
        for x in 0..19201 { list.rect(Rect::new((x % 120) as f32,0.0,1.0,1.0),Color::rgb(7)); }
        list.terminals.push(0..9600);
        list.terminals.push(9600+gap..19200+gap);
        frames.changes(&list,(120,400));
        for i in [0,9599,9600,19200] { list.instances[i].color = 11; }
        assert!(frames.changes(&list,(120,400)).is_empty());
        assert_eq!(frames.previous,list.instances);
        assert_eq!(frames.copied,list.instances.len());
        frames.changes(&list,(120,400));
        assert_eq!(frames.copied,0);
    }
}

#[test]
fn total_damage_requires_a_successful_frame_and_respects_forced_redraws() {
    let mut list = DrawList::default();
    let mut frames = Frames::default();
    let size = (200,100);
    list.instances.resize(50_000,Instance { rect:[1.0,2.0,3.0,4.0],..Default::default() });
    list.terminals.push(0..50_000);
    assert_eq!(frames.prepare(&list,size,false).presented(),Damage::Full);
    let bytes = std::mem::size_of_val(&list.instances[..]);
    assert_eq!(bytes,3_200_000);
    let mut uploaded = 0;
    for _ in 0..10 {
        let pending = frames.prepare(&list,size,false);
        if pending.damage() != &Damage::Unchanged { uploaded += bytes; }
    }
    assert_eq!(uploaded,0);
    list.instances[14].color = 7;
    assert!(matches!(frames.prepare(&list,size,false).damage(),Damage::Partial(_)));
    assert_eq!(frames.prepare(&list,size,false).presented(),Damage::Full);
    list.instances[14].color = 8;
    assert!(matches!(frames.prepare(&list,size,false).presented(),Damage::Partial(_)));
    assert_eq!(frames.copied,1);
    assert_eq!(frames.prepare(&list,size,true).presented(),Damage::Full);
    assert_eq!(frames.prepare(&list,(201,100),false).presented(),Damage::Full);
    frames.invalidate();
    assert_eq!(frames.prepare(&list,(201,100),false).presented(),Damage::Full);
    list.full_damage = true;
    assert_eq!(frames.prepare(&list,(201,100),false).presented(),Damage::Full);
}

#[test]
fn distant_changes_copy_two_instances_and_fragmentation_is_bounded() {
    let mut list = DrawList::default();
    let mut frames = Frames::default();
    for x in 0..19200 { list.rect(Rect::new((x%120) as f32,(x/120) as f32,1.0,1.0),Color::rgb(7)); }
    list.terminals.push(0..19200);
    frames.changes(&list,(120,160));
    for step in [19199,2,12] {
        for i in (0..19200).step_by(step) { list.instances[i].color ^= 1; }
        frames.changes(&list,(120,160));
        if step == 19199 { assert_eq!(frames.copied * std::mem::size_of::<Instance>(),128); }
        assert!(frames.patches.len() <= 8);
        assert!(frames.previous == list.instances);
    }
    list.instances.pop();
    list.terminals[0].end -= 1;
    frames.changes(&list,(120,160));
    assert!(frames.previous == list.instances);
}

fn painted(list: &DrawList, size: (u32,u32)) -> Vec<Vec<u64>> {
    let mut pixels = vec![vec![u64::from(list.clear.0);size.0 as usize];size.1 as usize];
    for i in &list.instances {
        let [x,y,w,h] = i.rect;
        for row in pixels.iter_mut().take((y+h).ceil() as usize).skip(y.floor() as usize) {
            for pixel in row.iter_mut().take((x+w).ceil() as usize).skip(x.floor() as usize) {
                *pixel = pixel.wrapping_mul(31).wrapping_add(u64::from(i.color)+1);
            }
        }
    }
    pixels
}

#[test]
fn reported_damage_covers_every_pixel_that_a_full_redraw_would_change() {
    random::rounds(400,|random| {
        let mut size = (40,30);
        let mut list = DrawList::default();
        let mut frames = Frames::default();
        let mut shown: Vec<Vec<u64>> = Vec::new();
        let mut partial = 0;
        let instance = |random: &mut random::Random| Instance {
            rect:[random.below(88) as f32 / 2.0,random.below(68) as f32 / 2.0,random.below(12) as f32 / 2.0,random.below(8) as f32 / 2.0],
            color:random.below(3) as u32,
            ..Default::default()
        };
        for _ in 0..24 { let i = instance(random); list.instances.push(i); }
        list.terminals = vec![2..10,12..22];
        for _ in 0..40 {
            for _ in 0..random.below(4) {
                let pane = *random.pick(&[0,1]);
                let range = list.terminals[pane].clone();
                match random.below(16) {
                    0 => size = (30+random.below(20) as u32,20+random.below(20) as u32),
                    1 => list.clear = Color(random.below(2) as u32),
                    2 => { let i = instance(random); *list.instances.last_mut().unwrap() = i; }
                    3..=5 => {
                        let i = instance(random);
                        list.instances.insert(range.start+random.below(range.len()+1),i);
                        list.terminals[pane].end += 1;
                        if pane == 0 { list.terminals[1] = list.terminals[1].start+1..list.terminals[1].end+1; }
                    }
                    6..=8 if !range.is_empty() => {
                        list.instances.remove(range.start+random.below(range.len()));
                        list.terminals[pane].end -= 1;
                        if pane == 0 { list.terminals[1] = list.terminals[1].start-1..list.terminals[1].end-1; }
                    }
                    _ if !range.is_empty() => { let i = instance(random); list.instances[range.start+random.below(range.len())] = i; }
                    _ => {}
                }
            }
            list.full_damage = random.below(12) == 0;
            let pending = frames.prepare(&list,size,random.below(12) == 0);
            if random.below(6) == 0 { continue; }
            let next = painted(&list,size);
            match pending.presented() {
                Damage::Full => {}
                Damage::Unchanged => assert_eq!(shown,next),
                Damage::Partial(rects) => {
                    partial += 1;
                    for (y,(old,new)) in shown.iter().zip(&next).enumerate() {
                        for (x,(old,new)) in old.iter().zip(new).enumerate() {
                            let covered = rects.iter().any(|r| (r.x..r.right).contains(&(x as i32)) && (r.y..r.bottom).contains(&(y as i32)));
                            assert!(covered || old == new,"{x},{y} outside {rects:?}");
                        }
                    }
                }
            }
            assert_eq!(frames.previous,list.instances);
            shown = next;
        }
        assert!(partial > 0);
    });
}
