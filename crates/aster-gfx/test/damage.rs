use super::*;
use crate::render::Rect;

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
