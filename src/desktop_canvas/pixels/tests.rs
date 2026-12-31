use super::*;
use serde_json::json;

fn png_url(width: u32, height: u32, rgba: &[u8]) -> String {
    let mut bytes = vec![];
    {
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(rgba)
            .unwrap();
    }
    format!("data:image/png;base64,{}", STANDARD.encode(bytes))
}

#[test]
fn clear_pixels_remain_clickable_and_alpha_blending_is_premultiplied() {
    let red = png_url(2, 1, &[255, 0, 0, 255, 255, 255, 255, 0]);
    let blue = png_url(1, 1, &[0, 0, 255, 128]);
    let frame = Cache::default()
        .frame(&json!({"tiles":[
            {"id":"red","x":0,"y":0,"url":red},
            {"id":"blue","x":0,"y":0,"url":blue},
            {"id":"blue","x":2,"y":0}
        ]}))
        .unwrap();
    let mut dst = [0; 4];
    frame.render(&mut dst, 4, Box2::screen(4, 1));
    assert_eq!(dst, [0xff7f0080, CLEAR, 0x80000080, CLEAR]);
    frame.render_wallpaper(&mut dst, 4, Box2::screen(4, 1));
    assert_eq!(dst, [0xff7f0080, CLEAR, 0x80000080, 0]);
    let empty = Frame::default();
    empty.render_wallpaper(&mut dst, 4, Box2::screen(2, 1));
    assert_eq!(dst, [0, 0, 0x80000080, 0]);
    frame.render_on(&mut dst, 4, Box2::screen(4, 1), 0);
    assert_eq!(dst, [0xff7f0080, 0, 0x80000080, 0]);
}

#[test]
fn translucent_boards_blend_over_icons_and_drop_obsolete_frames() {
    let mut cache = Cache::default();
    let screen = Box2::screen(3, 1);
    let mut dst = [CLEAR; 3];
    let icon = png_url(1, 1, &[255, 0, 0, 255]);
    let panel = png_url(2, 1, &[0, 0, 255, 128, 0, 255, 0, 255]);
    let base = json!({"id":"shortcut","x":0,"y":0,"url":icon});
    for k in 0..30 {
        let frame = cache
            .frame(&json!({"tiles":[base,{"id":format!("glass:{k}"),"x":0,"y":0,"url":panel}]}))
            .unwrap();
        assert_eq!(frame.count(screen), 1);
        assert_eq!(frame.glass_count(), 1);
        assert_eq!(cache.pixels, 3);
        frame.render(&mut dst, 3, screen);
        assert_eq!(dst, [0xff7f0080, 0xff00ff00, CLEAR]);
    }
    let clear = cache.frame(&json!({"tiles":[base]})).unwrap();
    clear.render(&mut dst, 3, screen);
    assert_eq!(dst, [0xffff0000, CLEAR, CLEAR]);
    assert_eq!(cache.pixels, 1);
}

#[test]
fn hover_reuse_move_and_hide_leave_no_ghost_icons() {
    let normal = png_url(1, 1, &[255, 0, 0, 255]);
    let hover = png_url(1, 1, &[0, 255, 0, 255]);
    let mut cache = Cache::default();
    let mut dst = [CLEAR; 12];
    let screen = Box2::screen(4, 3);
    let mut prev = Frame::default();
    for (input, expected, spot) in [
        (json!([{"id":"a","x":0,"y":1,"url":normal}]), 0xffff0000, 4),
        (
            json!([{"id":"a-hi","x":0,"y":1,"url":hover}]),
            0xff00ff00,
            4,
        ),
        (json!([{"id":"a","x":3,"y":2}]), 0xffff0000, 11),
        (json!([]), CLEAR, 0),
    ] {
        let next = cache.frame(&json!({"tiles":input})).unwrap();
        let dirty = prev.damage(&next, screen).unwrap();
        next.render(&mut dst, 4, dirty);
        let mut expected_output = [CLEAR; 12];
        expected_output[spot] = expected;
        assert_eq!(dst, expected_output);
        assert_eq!(next.damage(&next, screen), None);
        prev = next;
    }
}

#[test]
fn negative_and_off_screen_icons_are_clipped_even_after_resize() {
    let pixels = png_url(
        2,
        2,
        &[0, 0, 0, 0, 255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255],
    );
    let frame = Cache::default()
        .frame(&json!({"tiles":[
            {"id":"item","x":-1,"y":-1,"url":pixels},
            {"id":"item","x":1,"y":2},
            {"id":"item","x":i32::MIN,"y":0}
        ]}))
        .unwrap();
    let small = Box2::screen(2, 2);
    let large = Box2::screen(3, 4);
    assert_eq!(frame.count(small), 1);
    assert_eq!(frame.count(large), 2);
    let mut dst = [0; 12];
    frame.render(&mut dst, 2, small);
    assert_eq!(&dst[..4], &[0xff0000ff, CLEAR, CLEAR, CLEAR]);
    frame.render(&mut dst, 3, large);
    assert_eq!(
        &dst[6..],
        &[CLEAR, CLEAR, 0xffff0000, CLEAR, 0xff00ff00, 0xff0000ff]
    );
}

#[test]
fn drag_selection_band_is_removed_without_resending_images() {
    let image = png_url(1, 1, &[0, 255, 0, 255]);
    let mut cache = Cache::default();
    let first = cache
        .frame(&json!({"tiles":[{"id":"p","x":1,"y":1,"url":image}],"band":[-1,-1,4,4]}))
        .unwrap();
    let second = cache
        .frame(&json!({"tiles":[{"id":"p","x":1,"y":1}]}))
        .unwrap();
    let screen = Box2::screen(4, 4);
    let mut dst = [0; 16];
    first.render(&mut dst, 4, screen);
    assert_ne!(dst[0], CLEAR);
    assert_ne!(dst[0], dst[2]);
    assert_ne!(dst[5], 0xff00ff00);
    let dirty = first.damage(&second, screen).unwrap();
    assert_eq!(dirty, Box2::screen(3, 3));
    second.render(&mut dst, 4, dirty);
    let mut output = [CLEAR; 16];
    output[5] = 0xff00ff00;
    assert_eq!(dst, output);
}

#[test]
fn malformed_frame_does_not_pollute_cache() {
    let image = png_url(1, 1, &[0, 0, 0, 0]);
    let extra_wide = png_url(MAX_EDGE + 1, 1, &vec![0; 4 * (MAX_EDGE + 1) as usize]);
    let mut cache = Cache::default();
    for invalid in [
        json!([{"id":"a","x":0,"y":0,"url":image},{"id":"missing","x":0,"y":0}]),
        json!([{"id":"a","x":i32::MAX,"y":0,"url":image}]),
        json!([{"id":"a","x":1,"y":0,"url":extra_wide}]),
        json!([{"id":"a","x":0,"y":0,"url":"data:image/png;base64,AAAA"}]),
        json!([{"id":"a","x":0,"y":0,"url":"file:///not-a-png"}]),
    ] {
        assert!(cache.frame(&json!({"tiles":invalid})).is_none());
        assert!(cache.icons.is_empty());
        assert!(cache.glass.is_empty());
        assert_eq!(cache.pixels, 0);
    }
}

#[test]
fn clear_background_fast_path_is_bit_exact_for_all_alpha_values() {
    for alpha in 0..=255u8 {
        let fg = premultiply(51, 223, 117, alpha);
        let contribution = (255 - u32::from(alpha) + 127) / 255;
        assert_eq!(over(fg, CLEAR), fg + (contribution << 24));
    }
}

#[test]
fn repeated_glass_art_is_shared_only_while_visible() {
    let mut cache = Cache::default();
    let ink = png_url(2, 1, &[255, 0, 0, 255, 0, 0, 255, 128]);
    let panel = |id: &str, x: i32| json!({"id":id,"x":x,"y":0,"url":ink});
    let old = cache
        .frame(&json!({"tiles":[panel("glass:1",0),panel("glass:2",2)]}))
        .unwrap();
    assert!(Rc::ptr_eq(&old.layers[0].image, &old.layers[1].image));
    assert_eq!(cache.glass.len(), 1);
    let next = cache
        .frame(&json!({"tiles":[panel("glass:3",0),panel("glass:4",2)]}))
        .unwrap();
    assert!(Rc::ptr_eq(&old.layers[0].image, &next.layers[0].image));
    assert_eq!(old.damage(&next, Box2::screen(4, 1)), None);
    let bad = json!({"tiles":[{"id":"glass:new","x":0,"y":0,"url":png_url(1,1,&[1,2,3,4])},
                             {"id":"missing","x":0,"y":0}]});
    assert!(cache.frame(&bad).is_none());
    assert_eq!(cache.glass.len(), 1);
    assert!(cache.glass.contains_key(ink.as_str()));
    let weak = Rc::downgrade(&old.layers[0].image);
    drop(old);
    drop(next);
    cache.frame(&json!({"tiles":[]})).unwrap();
    assert!(cache.glass.is_empty() && cache.icons.is_empty());
    assert!(weak.upgrade().is_none());
}

#[test]
fn inserting_an_icon_does_not_dirty_far_away_boards() {
    let mut cache = Cache::default();
    let screen = Box2::screen(7680, 2160);
    let icon = png_url(1, 1, &[0, 255, 0, 255]);
    let panel = json!({"id":"glass:1","x":7600,"y":2100,"url":icon});
    let before = cache.frame(&json!({"tiles":[panel]})).unwrap();
    let after = cache
        .frame(&json!({"tiles":[
        {"id":"shortcut","x":5,"y":7,"url":icon},panel]}))
        .unwrap();
    let tiny = Box2::bounds(5, 7, 1, 1);
    assert_eq!(before.damage(&after, screen), tiny);
    assert_eq!(after.damage(&before, screen), tiny);
}

#[test]
fn single_hover_recomposes_only_the_modified_pixels_in_a_glass_chunk() {
    let mut cache = Cache::default();
    let mut rgba = [12u8, 28, 36, 95].repeat(512 * 512);
    let under = png_url(1, 1, &[0, 255, 0, 255]);
    let upper = png_url(1, 1, &[0, 0, 255, 77]);
    let art = |id: &str, buf: &[u8]| {
        json!({"tiles":[
        {"id":"item","x":41,"y":41,"url":under},
        {"id":id,"x":-1,"y":-2,"url":png_url(512,512,buf)},
        {"id":"glass:top","x":41,"y":41,"url":upper}]})
    };
    let screen = Box2::screen(512, 512);
    let before = cache.frame(&art("glass:1", &rgba)).unwrap();
    rgba[..4].copy_from_slice(&[1, 2, 3, 255]);
    let outside = cache.frame(&art("glass:2", &rgba)).unwrap();
    assert_eq!(before.damage(&outside, screen), None);
    for y in 43..67 {
        for x in 42..66 {
            let at = (512 * y + x) * 4;
            rgba[at..at + 4].copy_from_slice(&[255, 0, 0, 103]);
        }
    }
    let after = cache.frame(&art("glass:3", &rgba)).unwrap();
    let dirty = before.damage(&after, screen).unwrap();
    assert_eq!(Some(dirty), Box2::bounds(41, 41, 24, 24));
    let mut partial = vec![0; 512 * 512];
    let mut whole = vec![0; partial.len()];
    before.render(&mut partial, 512, screen);
    after.render(&mut partial, 512, dirty);
    after.render(&mut whole, 512, screen);
    assert_eq!(partial, whole);
}
