//! The label sheet without a raster: cells in rows inside the page, the list's reservation, the
//! mesh's primitive numbers across parts, nothing kept past a cancel or into the next geometry,
//! and no place or colour in debug output.

use kumochi_protocol::message::SceneId;
use kumochi_scene::{Frame, GlobalBudget, SceneView, display::Prim, theme::Theme};
use kumochi_shell_core::presenter::Stage;

use super::{cache, empty_rect, fixture, label};
use crate::{
    BuildInput, Color, Cursor, Failure, FrameBuf, GeometryId, Label, LabelHalo, Mesh, Placed,
    RenderCache, Shape, Sheet, Stager,
    limits::{BATCH_TEXT_BYTES, MAX_LABELS},
    record,
    stage::{colour_glyphs, fixed, label_words, ring, unfixed},
};

fn ink() -> Label {
    Label {
        baseline: 0,
        left: 1,
        anchor: [0.0; 2],
        color: Color {
            rgb: 0x33_66_99,
            opacity: 1.0,
        },
        recolour: true,
        halo: LabelHalo::Off,
        scale: 256,
    }
}

fn text_paints(view: &SceneView, samples: &[(u64, Option<u32>)]) -> Vec<(u32, u32)> {
    let mut staged = Stager::new().stage(view);
    let cache = super::render(&*staged);
    let mut input = BuildInput::new();
    assert_eq!(input.add(cache, Cursor::START), Ok(None));
    let mut sheet = Sheet::new();
    sheet.begin(cache.id());
    sheet
        .extend(
            &input,
            input.part(cache.id()).expect("part"),
            |sheet, prim, shape| {
                let Shape::Text {
                    color, halo, text, ..
                } = shape
                else {
                    panic!("label")
                };
                let text = str::from_utf8(input.text(text).expect("label bytes")).expect("UTF-8");
                sheet.place(
                    prim,
                    [5, 5],
                    Label {
                        color,
                        halo,
                        recolour: !colour_glyphs(text),
                        ..ink()
                    },
                )?;
                Ok(())
            },
        )
        .expect("placed");
    let paints = sheet
        .placed()
        .iter()
        .map(|placed| {
            let words = label_words(placed, sheet.halo());
            assert_eq!(words[5], 1.0_f32.to_bits());
            assert_eq!(words[9], 0.9_f32.to_bits());
            (words[7], words[8])
        })
        .collect();
    let handles: Vec<_> = cache.sources().iter().map(|source| source.0).collect();
    for &(now, expected) in samples {
        let mut frame = Frame::new();
        view.frame(now, &mut frame).expect("sample");
        let mut buf = FrameBuf::new();
        assert_eq!(
            record(&mut buf, SceneId(7), None, None, None, &frame, &mut *staged),
            Ok(true)
        );
        let records = buf.records(&buf.pictures()[0]);
        assert_eq!(records.len(), handles.len());
        for record in records {
            let tracked =
                handles[usize::try_from(record.object).expect("index")] == super::handle(1);
            assert_eq!(
                record.color.map(|color| color.rgb),
                if tracked { expected } else { None }
            );
        }
    }
    paints
}

#[test]
fn only_static_overlay_text_can_switch_its_ring_even_after_a_colour_track_retires() {
    let put = r##"{"step":{"id":"start","put":[
        {"text":{"id":"a","at":[50,90],"text":"A","color":"#654321","enter":"none"}},
        {"text":{"id":"b","at":[150,90],"text":"B","color":"#654321","enter":"none"}},
        {"text":{"id":"c","at":[250,90],"text":"C","enter":"none"}},
        {"text":{"id":"d","at":[350,90],"text":"A★","color":"#654321","enter":"none"}}]}}"##;
    let track = r##"{"step":{"id":"tint","put":[{"anim":{"target":"b","track":"color","keys":[[0,"#654321"],[100,"white"],[200,"white"]]}}]}}"##;
    let reset = r##"{"step":{"id":"reset","set":[{"target":"b","color":"#654321"}]}}"##;
    let brown = 0x65_43_21;
    let white = 0xf3_f1_f8;
    let dark = 0x1d_1b_26;
    let light = 0xfa_f9_ff;
    let both = [(brown, light), (brown, light), (white, dark), (brown, dark)];
    let one = [(brown, light), (brown, dark), (white, dark), (brown, dark)];
    let view = fixture::overlay(Theme::default(), &[put, track]);
    assert_eq!(
        text_paints(
            &view,
            &[
                (0, Some(brown)),
                (100, Some(white)),
                (fixture::SETTLED, Some(white))
            ]
        ),
        one
    );
    let successor = SceneView::new(view.layout(), view.activated());
    assert_eq!(
        text_paints(&successor, &[(fixture::SETTLED, Some(white))]),
        one
    );
    for steps in [&[put][..], &[put, track, reset]] {
        assert_eq!(
            text_paints(
                &fixture::overlay(Theme::default(), steps),
                &[(fixture::SETTLED, None)]
            ),
            both
        );
    }
}

#[test]
fn the_inverse_ring_is_only_for_a_built_in_pair_that_passes_on_both_grounds() {
    let put = r##"{"step":{"id":"start","put":[
        {"text":{"id":"a","at":[50,90],"text":"A","color":"white"}},
        {"text":{"id":"b","at":[150,90],"text":"B","color":"#777777"}},
        {"text":{"id":"c","at":[250,90],"text":"C"}},
        {"text":{"id":"d","at":[350,90],"text":"D","color":"#9a9a9c"}},
        {"text":{"id":"e","at":[420,90],"text":"E","color":"#5d6666"}}]}}"##;
    let light = 0xfa_f9_ff;
    let custom = Theme {
        accent: Theme::default().accent,
        ..Theme::light()
    };
    for (theme, ring) in [(Theme::light(), 0x1d_1b_26), (custom, light)] {
        assert_eq!(
            text_paints(&fixture::overlay(theme, &[put]), &[]),
            [
                (0xf3_f1_f8, ring),
                (0x77_77_77, light),
                (0x1b_1a_2b, light),
                (0x9a_9a_9c, light),
                (0x5d_66_66, light)
            ]
        );
    }
    let dark = 0x1d_1b_26;
    assert_eq!(
        text_paints(&fixture::overlay(Theme::default(), &[put]), &[]),
        [
            (0xf3_f1_f8, dark),
            (0x77_77_77, dark),
            (0xf3_f1_f8, dark),
            (0x9a_9a_9c, dark),
            (0x5d_66_66, dark)
        ]
    );
}

/// Mutation: any of the item's fills taken as behind its words, where a title, an arrow label, an
/// emphasised row's cell or a word in an L's cutout or over a notch takes an ink picked for a fill
/// that isn't. Or concave outlines left out, where a word whole on one loses its ink.
#[test]
fn only_words_on_their_item_s_own_solid_fill_keep_an_ink_apart_from_a_colour_track() {
    let put = r#"{"step":{"id":"s","put":[
        {"diagram":{"id":"g","title":"title"}},
        {"node":{"id":"a","in":"g","label":"box","sub":"sub"}},
        {"node":{"id":"b","in":"g","shape":"diamond","label":"diamond"}},
        {"edge":{"id":"e","in":"g","from":"a","to":"b","label":"arrow"}},
        {"shape":{"id":"f","kind":"rect","box":[0,0,80,40],"fill":"blue","label":"filled"}},
        {"shape":{"id":"o","kind":"rect","box":[0,50,80,40],"label":"outline"}},
        {"shape":{"id":"u","kind":"rect","box":[10.2,0,80,80],"width":0,"fill":"blue","label":"wall to wall"}},
        {"shape":{"id":"k","kind":"circle","box":[90,0,60,60],"fill":"blue","label":"round"}},
        {"shape":{"id":"l","kind":"polygon","fill":"blue","label":"cutout",
            "points":[[0,0],[240,0],[240,40],[40,40],[40,240],[0,240]]}},
        {"shape":{"id":"n","kind":"polygon","fill":"blue","label":"clear",
            "points":[[0,0],[240,0],[240,240],[140,240],[140,130],[100,130],[100,240],[0,240]]}},
        {"shape":{"id":"p","kind":"polygon","fill":"blue","label":"partly",
            "points":[[0,0],[240,0],[240,240],[140,240],[140,122],[100,122],[100,240],[0,240]]}},
        {"text":{"id":"t","at":[200,20],"text":"text"}},
        {"callout":{"id":"c","target":[300,20],"text":"callout"}},
        {"table":{"id":"w","cols":["column"]}},
        {"row":{"id":"r","in":"w","cells":["row"],"emphasis":true}}]}}"#;
    for (theme, inks) in [
        (Theme::default(), [0xf3_f1_f8, 0x1d_1b_26]),
        (Theme::light(), [0x1b_1a_2b, 0xfa_f9_ff]),
    ] {
        let view = fixture::overlay(theme, &[put]);
        let staged = Stager::new().stage(&view);
        let cache = super::render(&*staged);
        let mut input = BuildInput::new();
        assert_eq!(input.add(cache, Cursor::START), Ok(None));
        let part = input.part(cache.id()).expect("part");
        let mut filled = Vec::new();
        let mut others = Vec::new();
        for shape in part
            .objects
            .iter()
            .flat_map(|object| input.shapes(object).expect("shapes"))
        {
            let Shape::Text { text, halo, .. } = *shape else {
                continue;
            };
            let text = str::from_utf8(input.text(text).expect("label bytes")).expect("UTF-8");
            let placed = Placed {
                prim: 0,
                cell: [0; 4],
                label: Label { halo, ..ink() },
            };
            let words = label_words(&placed, part.halo);
            if words[6] & 2 == 0 {
                others.push(text);
            } else {
                assert_eq!(words[8..], inks, "{text}: the palette's two inks");
                filled.push(text);
            }
        }
        filled.sort_unstable();
        others.sort_unstable();
        assert_eq!(
            filled,
            [
                "box",
                "callout",
                "clear",
                "column",
                "diamond",
                "filled",
                "round",
                "sub",
                "wall to wall"
            ]
        );
        assert_eq!(
            others,
            [
                "arrow", "cutout", "outline", "partly", "row", "text", "title"
            ]
        );
    }
}

/// Mutation: a chart's frame or a pie's slices left out, where a colour track hides the words on
/// them; or the frame taken without looking, where a word past its edge takes an ink picked for a
/// fill that isn't behind it.
#[test]
fn a_chart_s_words_keep_an_ink_apart_from_a_colour_track_on_its_frame_and_its_slices() {
    let words = |kind: &str, bounds: &str, title: &str, series: &[&str]| {
        let mut put = vec![format!(
            r#"{{"chart":{{"id":"c","box":{bounds},"kind":"{kind}","title":"{title}",
                "categories":["a","b","c"],"x":{{"label":"across"}},"y":{{"label":"up"}}}}}}"#
        )];
        put.extend((0..).zip(series).map(|(n, data)| {
            format!(r#"{{"series":{{"id":"s{n}","in":"c","name":"name {n}","data":{data}}}}}"#)
        }));
        let step = format!(r#"{{"step":{{"id":"s","put":[{}]}}}}"#, put.join(","));
        let staged = Stager::new().stage(&fixture::overlay(Theme::default(), &[&step]));
        let cache = super::render(&*staged);
        let mut input = BuildInput::new();
        assert_eq!(input.add(cache, Cursor::START), Ok(None));
        let part = input.part(cache.id()).expect("part");
        let mut words = Vec::new();
        for object in part.objects {
            for shape in input.shapes(object).expect("shapes") {
                if let Shape::Text { text, halo, .. } = *shape {
                    let text = input.text(text).expect("label bytes").to_vec();
                    words.push((
                        String::from_utf8(text).expect("UTF-8"),
                        halo == LabelHalo::Filled,
                    ));
                }
            }
        }
        words
    };
    let bounds = "[10.2,0.3,400,260]";
    let bars = words("bar", bounds, "bars", &["[1,2,1]", "[2,1,2]"]);
    for name in [
        "bars", "name 0", "name 1", "up", "0", "2", "a", "c", "across",
    ] {
        assert!(bars.contains(&(name.to_owned(), true)), "{name}: {bars:?}");
    }
    assert!(bars.iter().all(|(_, filled)| *filled), "{bars:?}");
    let on = |names: &[&str]| -> Vec<_> {
        names
            .iter()
            .map(|name| ((*name).to_owned(), true))
            .collect()
    };
    // The 60% label reaches past the disc here, and each of two pies has only half of it.
    assert_eq!(
        words("pie", bounds, "pie", &["[60,30,10]"]),
        on(&["pie", "a 60%", "b 30%", "c 10%"])
    );
    assert_eq!(
        words("pie", bounds, "pie", &["[3,1]", "[1]"]),
        on(&["pie", "name 0", "name 1", "a 60%", "b 20%", "a 20%"])
    );
    assert_eq!(
        words("pie", "[0,0,400,172]", "pie", &["[40,30,30]"]),
        on(&["pie", "a 40%", "b 30%", "c 30%"])
    );
    let small = words(
        "bar",
        "[0,0,60,30]",
        "a title that wraps past the frame",
        &["[1]"],
    );
    assert!(
        !small.is_empty() && small.iter().all(|(_, filled)| !filled),
        "{small:?}"
    );
}

fn place(sheet: &mut Sheet, size: [u16; 2]) -> Result<[u16; 2], Failure> {
    sheet.place(0, size, ink())
}

#[test]
fn a_raster_scale_is_stored_positive_between_one_and_the_most() {
    assert_eq!(fixed(1.0), 256);
    assert_eq!(fixed(1.25), 320);
    assert_eq!(fixed(2.0), 512);
    assert_eq!(fixed(4.0), 1_024);
    assert_eq!(fixed(0.0), 256, "never under 1");
    assert_eq!(fixed(9.0), 1_024, "nor over the most");
    assert_eq!(fixed(f32::NAN), 256);
    // What is stored is what the shader decodes, so the cell and the draw agree.
    for scale in [1.0, 1.25, 1.6, 2.0, 4.0] {
        assert!(
            (unfixed(fixed(scale)) - scale).abs() <= 1.0 / 512.0,
            "{scale}"
        );
    }
    assert_eq!(unfixed(512), 2.0);
}

#[test]
fn cells_pack_left_to_right_in_rows_and_the_page_refuses_what_it_cant_hold() {
    let mut sheet = Sheet::new();
    sheet.begin(GeometryId(1));
    assert_eq!(place(&mut sheet, [1000, 10]), Ok([0, 0]));
    assert_eq!(
        place(&mut sheet, [1048, 20]),
        Ok([1000, 0]),
        "a cell fills its row to the page's edge"
    );
    assert_eq!(
        place(&mut sheet, [1, 5]),
        Ok([0, 20]),
        "the next row starts below the row's tallest cell"
    );
    assert_eq!(
        place(&mut sheet, [2049, 1]),
        Err(Failure::Label),
        "wider than the page"
    );
    assert_eq!(
        place(&mut sheet, [20_002, 1]),
        Err(Failure::Label),
        "a label at the largest size"
    );
    assert_eq!(
        place(&mut sheet, [1, 321]),
        Err(Failure::Label),
        "taller than the page"
    );
    assert_eq!(
        place(&mut sheet, [1, 1]),
        Ok([1, 20]),
        "a refusal moved nothing"
    );
    assert_eq!(
        place(&mut sheet, [2048, 295]),
        Ok([0, 25]),
        "a page-wide cell in the last row"
    );
    assert_eq!(
        place(&mut sheet, [1, 1]),
        Err(Failure::Label),
        "one row past the bottom"
    );
    let cells: Vec<[u16; 4]> = sheet.placed().iter().map(|placed| placed.cell).collect();
    assert_eq!(
        cells,
        [
            [0, 0, 1000, 10],
            [1000, 0, 1048, 20],
            [0, 20, 1, 5],
            [1, 20, 1, 1],
            [0, 25, 2048, 295]
        ]
    );
}

#[test]
fn a_sheet_takes_max_labels_and_fails_one_more_with_room_left_on_the_page() {
    let mut sheet = Sheet::new();
    sheet.begin(GeometryId(1));
    for n in 0..MAX_LABELS {
        assert!(place(&mut sheet, [1, 1]).is_ok(), "label {n} fits");
    }
    assert_eq!(
        place(&mut sheet, [1, 1]),
        Err(Failure::Label),
        "the page has room and the list doesn't"
    );
    assert_eq!(sheet.placed().len(), MAX_LABELS);
    assert_eq!(
        sheet.placed().last().map(|placed| placed.cell),
        Some([2047, 1, 1, 1])
    );
    assert_eq!(sheet.reserved(), Sheet::BYTES, "the list never grew");
}

#[test]
fn labels_carry_the_mesh_primitive_number_across_a_continued_part() {
    let mut prims = vec![empty_rect()];
    prims.extend(vec![label(&"🙂".repeat(400)); BATCH_TEXT_BYTES / 1600]);
    prims.push(label(&"🙂".repeat(BATCH_TEXT_BYTES % 1600 / 4)));
    prims.extend([empty_rect(), label("a")]);
    let two = cache(3, 2, &prims);
    let (mut input, mut mesh, mut sheet) = (BuildInput::new(), Mesh::new(), Sheet::new());
    mesh.begin(two.id());
    sheet.begin(two.id());
    let (mut from, mut froms, mut numbers) = (Cursor::START, Vec::new(), Vec::new());
    for _ in 0..2 {
        input.wipe();
        let to = input.add(&two, from).expect("each batch copies");
        mesh.extend(&input).expect("the mesh takes each part");
        let part = input.part(two.id()).expect("the batch holds a part");
        froms.push(part.from);
        let first = sheet.placed().len();
        sheet
            .extend(&input, part, |sheet: &mut Sheet, prim: u32, _: Shape| {
                sheet.place(prim, [1, 1], ink()).map(drop)
            })
            .expect("every label fits");
        let prims = sheet.placed()[first..].iter().take(3);
        numbers.push(prims.map(|placed| placed.prim).collect::<Vec<_>>());
        from = to.expect("a later batch holds the rest");
    }
    input.wipe();
    assert_eq!(
        froms,
        [
            Cursor::START,
            Cursor {
                object: 0,
                prim: 166
            }
        ],
        "the second part continues an object"
    );
    assert_eq!(
        numbers,
        [vec![1, 2, 3], vec![166, 168, 169]],
        "a rect takes a number too"
    );
}

#[test]
fn a_cancelled_build_keeps_no_labels_and_a_restart_fails_the_same_way() {
    let labels = cache(4, 1, &[label("a"), label("b")]);
    let mut input = BuildInput::new();
    assert_eq!(input.add(&labels, Cursor::START), Ok(None));
    let part = input.part(labels.id()).expect("its part");
    let wide = |sheet: &mut Sheet, prim: u32, _: Shape| {
        let size = if prim == 0 { [1, 1] } else { [2049, 1] };
        sheet.place(prim, size, ink()).map(drop)
    };
    let mut sheet = Sheet::new();
    for start in ["first", "restart"] {
        sheet.begin(labels.id());
        assert_eq!(
            sheet.extend(&input, part, wide),
            Err(Failure::Label),
            "{start}"
        );
        assert_eq!(
            sheet.placed().len(),
            1,
            "the {start}'s first label was placed"
        );
        sheet.cancel();
        assert!(
            sheet.placed().is_empty(),
            "the cancelled {start} keeps none"
        );
        sheet.finish();
        assert_eq!(
            sheet.geometry(),
            None,
            "nothing finishes after the {start}'s cancel"
        );
    }
    sheet.begin(labels.id());
    sheet
        .extend(&input, part, |sheet: &mut Sheet, prim: u32, _: Shape| {
            sheet.place(prim, [1, 1], ink()).map(drop)
        })
        .expect("both fit");
    sheet.finish();
    sheet.cancel();
    input.wipe();
    assert_eq!(
        sheet.geometry(),
        Some(labels.id()),
        "a finished build stays"
    );
    assert_eq!(sheet.placed().len(), 2);
}

#[test]
fn a_sheet_and_its_labels_show_no_place_or_colour_in_debug() {
    let mut sheet = Sheet::new();
    sheet.begin(GeometryId(1));
    let label = Label {
        baseline: 37,
        left: 3,
        anchor: [987.5, 654.25],
        color: Color {
            rgb: 0xAB_CD_EF,
            opacity: 0.5,
        },
        recolour: false,
        halo: LabelHalo::Page,
        scale: 256,
    };
    sheet.place(4321, [1234, 56], label).expect("it fits");
    let shown = format!("{sheet:?} {:?} {label:?}", sheet.placed());
    for planted in [
        "4321", "1234", "56", "37", "987", "654", "abcdef", "ABCDEF", "11259375", "0.5",
    ] {
        assert!(!shown.contains(planted), "{planted} is in {shown}");
    }
}

#[test]
fn a_second_geometry_starts_on_an_empty_sheet_after_a_finished_one() {
    let first = cache(5, 1, &[empty_rect(), label("a"), label("b")]);
    let second = cache(6, 1, &[label("c")]);
    let (mut input, mut sheet) = (BuildInput::new(), Sheet::new());
    for labels in [&first, &second] {
        input.wipe();
        assert_eq!(input.add(labels, Cursor::START), Ok(None));
        let part = input.part(labels.id()).expect("its part");
        sheet.begin(labels.id());
        assert_eq!(
            sheet.geometry(),
            None,
            "nothing is finished while it builds"
        );
        sheet
            .extend(&input, part, |sheet: &mut Sheet, prim: u32, _: Shape| {
                sheet.place(prim, [100, 10], ink()).map(drop)
            })
            .expect("every label fits");
        sheet.finish();
    }
    input.wipe();
    assert_eq!(sheet.geometry(), Some(second.id()));
    let placed: Vec<(u32, [u16; 4])> = sheet
        .placed()
        .iter()
        .map(|placed| (placed.prim, placed.cell))
        .collect();
    assert_eq!(
        placed,
        [(0, [0, 0, 100, 10])],
        "only the second geometry's label, numbered and placed from the start"
    );
}

#[test]
fn colour_glyphs_are_the_emoji_presentation_ranges_and_the_selector() {
    let flagged = [
        0x231A, 0x231B, 0x23E9, 0x23EC, 0x23F0, 0x23F3, 0x25FD, 0x25FE, 0x2600, 0x27BF, 0x2B1B,
        0x2B1C, 0x2B50, 0x2B55, 0xFE0F, 0x1_F000, 0x1_FAFF,
    ];
    let plain = [
        0x2319, 0x231C, 0x23E8, 0x23ED, 0x23EF, 0x23F1, 0x23F2, 0x23F4, 0x25FC, 0x25FF, 0x27C0,
        0x2B1A, 0x2B1D, 0x2B4F, 0x2B51, 0x2B54, 0x2B56, 0xFE0E, 0x1_EFFF, 0x1_FB00,
    ];
    let text = |scalar: u32| format!("a{}b", char::from_u32(scalar).expect("a scalar"));
    for scalar in flagged {
        assert!(
            colour_glyphs(&text(scalar)),
            "U+{scalar:X} is drawn in colour"
        );
    }
    for scalar in plain {
        assert!(!colour_glyphs(&text(scalar)), "U+{scalar:X} is not");
    }
}

/// Whether no geometry follows text in `prims`, which drawing each record's labels after its
/// geometry needs.
fn text_last(prims: &[Prim]) -> bool {
    let text = |prim: &Prim| matches!(prim, Prim::Text { .. });
    prims.iter().skip_while(|prim| !text(prim)).all(text)
}

/// The body of each step record in a recorded response, found by matching its braces outside
/// strings.
pub(super) fn steps(response: &str) -> Vec<String> {
    let mut steps = Vec::new();
    let mut rest = response;
    while let Some(at) = rest.find(r#"{"step":"#) {
        let body = &rest[at + r#"{"step":"#.len()..];
        let (mut depth, mut quoted, mut escaped) = (0, false, false);
        let end = body
            .char_indices()
            .find_map(|(at, character)| {
                match (quoted, escaped, character) {
                    (true, true, _) => escaped = false,
                    (true, false, '\\') => escaped = true,
                    (true, false, '"') => quoted = false,
                    (false, _, '"') => quoted = true,
                    (false, _, '{') => depth += 1,
                    (false, _, '}') => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(at + 1);
                        }
                    }
                    _ => {}
                }
                None
            })
            .expect("a closed step");
        steps.push(body[..end].to_owned());
        rest = &body[end..];
    }
    steps
}

#[test]
fn every_paint_item_of_the_recorded_drawings_ends_with_its_text() {
    assert!(
        !text_last(&[label("a"), empty_rect()]),
        "the check sees geometry after text"
    );
    let drawings = [
        include_str!("../../../brain/fixtures/responses/draw_water_cycle.json"),
        include_str!("../../../brain/fixtures/responses/draw_y_squared_1.json"),
        include_str!("../../../brain/fixtures/responses/draw_y_squared_2.json"),
        include_str!("../../../scene/tests/fixtures/canvas-graph.json"),
    ];
    let mut budget = GlobalBudget::default();
    for (n, drawing) in drawings.iter().enumerate() {
        let steps = steps(drawing);
        let frame = fixture::sample(&fixture::view(&format!("d{n}"), &steps, &mut budget));
        let items: Vec<_> = frame.paint_items().collect();
        assert!(
            items
                .iter()
                .any(|(_, _, prims)| prims.iter().any(|prim| matches!(prim, Prim::Text { .. }))),
            "drawing {n} has text"
        );
        for (item, first, prims) in items {
            assert!(
                text_last(prims),
                "drawing {n}: geometry after text in {:?} from {first}",
                item.handle
            );
        }
    }
}

const RING_STRIDE: usize = 36;

/// A 9 by 9 cell at the page's corner with one opaque ink pixel in its middle, and the ring's
/// pixel at `[x, y]`, in B, G, R, A order, after ringing it in `halo` as a label with
/// `recolour`, or as one the halo's own `halo` flag leaves out.
fn ringed(halo: Option<Color>, (recolour, flagged): (bool, bool), [x, y]: [usize; 2]) -> [u8; 4] {
    let mut sheet = Sheet::new();
    sheet.begin(GeometryId(1));
    let label = Label {
        recolour,
        halo: if flagged {
            LabelHalo::Page
        } else {
            LabelHalo::Off
        },
        ..ink()
    };
    sheet.place(0, [9, 9], label).expect("it fits");
    let mut pixels = vec![0_u8; RING_STRIDE * 9];
    pixels[4 * RING_STRIDE + 4 * 4..][..4].copy_from_slice(&[9, 9, 9, 255]);
    ring(sheet.placed(), halo, &mut pixels, 36);
    let at = y * RING_STRIDE + x * 4;
    [pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]]
}

#[test]
fn a_recolourable_label_s_halo_is_coverage_in_red_two_pixels_round_its_ink_and_nowhere_else() {
    let halo = Some(Color {
        rgb: 0x20_40_60,
        opacity: 0.9,
    });
    let red = |at| ringed(halo, (true, true), at)[2];
    assert_eq!(red([4, 4]), 0, "under the ink the halo is hidden by it");
    assert_eq!(red([4, 2]), 255, "two straight up");
    assert_eq!(red([2, 3]), 255, "two across and one up");
    assert_eq!(red([3, 3]), 255, "diagonal");
    assert_eq!(red([2, 2]), 0, "two across and two up is past the disc");
    assert_eq!(red([4, 1]), 0, "three up");
    assert_eq!(
        ringed(halo, (true, true), [4, 4]),
        [0, 0, 0, 255],
        "ink coverage stays in alpha"
    );
    assert_eq!(
        ringed(halo, (true, true), [4, 3])[3],
        0,
        "the halo adds no alpha"
    );
}

#[test]
fn a_label_with_colour_glyphs_gets_its_halo_composited_under_its_ink() {
    let halo = Some(Color {
        rgb: 0x20_40_60,
        opacity: 0.5,
    });
    assert_eq!(
        ringed(halo, (false, true), [4, 2]),
        [48, 32, 16, 128],
        "half of the halo's paint, premultiplied"
    );
    assert_eq!(
        ringed(halo, (false, true), [4, 4]),
        [9, 9, 9, 255],
        "the ink pixel is as it was"
    );
    assert_eq!(
        ringed(halo, (false, true), [4, 6]),
        [48, 32, 16, 128],
        "two below the ink"
    );
    assert_eq!(
        ringed(halo, (false, true), [4, 7]),
        [0; 4],
        "three below it is past the halo"
    );
}

#[test]
fn no_halo_paint_or_a_label_outside_it_is_left_as_drawn() {
    let halo = Some(Color {
        rgb: 0x20_40_60,
        opacity: 0.9,
    });
    assert_eq!(ringed(None, (true, true), [4, 2]), [0; 4], "no paint");
    assert_eq!(ringed(halo, (true, false), [4, 2]), [0; 4], "not flagged");
}

/// An item as the layout marks it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Item {
    Haloed,
    Plain,
}

/// Whether the one text of an item of `prims`, under the item's `halo` bit and a halo paint, is
/// copied as haloed.
fn text_is_haloed(prims: Vec<Prim>, item: Item) -> bool {
    let cache = RenderCache::of(
        7,
        Some(kumochi_scene::display::Paint::from(
            kumochi_scene::record::Rgb::try_from(0x11_22_33).expect("a colour"),
        )),
        vec![(
            super::handle(0),
            1.0,
            std::sync::Arc::from(prims),
            item == Item::Haloed,
        )],
    );
    let mut input = BuildInput::new();
    input.add(&cache, Cursor::START).expect("it copies");
    let part = input.part(cache.id()).expect("its part");
    part.objects
        .iter()
        .flat_map(|object| input.shapes(object).expect("shapes"))
        .any(|shape| matches!(shape, Shape::Text { halo, .. } if halo.rings()))
}

#[test]
fn free_text_in_a_haloed_item_is_haloed_and_text_on_the_item_s_own_fill_or_in_a_plain_item_is_not()
{
    assert!(text_is_haloed(vec![label("a")], Item::Haloed), "free text");
    assert!(
        text_is_haloed(vec![empty_rect(), label("a")], Item::Haloed),
        "text beside an outline only"
    );
    assert!(
        !text_is_haloed(vec![filled_rect(), label("a")], Item::Haloed),
        "text on a filled rect"
    );
    assert!(
        !text_is_haloed(vec![label("a")], Item::Plain),
        "an item without a halo"
    );
}

fn filled_rect() -> Prim {
    match empty_rect() {
        Prim::Rect {
            rect,
            radius,
            border,
            ..
        } => Prim::Rect {
            rect,
            radius,
            fill: Some(super::paint()),
            border,
        },
        other => other,
    }
}

#[test]
fn a_whole_cell_of_scattered_ink_is_ringed_as_a_pixel_by_pixel_reading_of_the_disc() {
    const WIDTH: i32 = 13;
    const HEIGHT: i32 = 11;
    let mut sheet = Sheet::new();
    sheet.begin(GeometryId(1));
    let label = Label {
        halo: LabelHalo::Page,
        ..ink()
    };
    sheet.place(0, [13, 11], label).expect("it fits");
    let at = |x: i32, y: i32| usize::try_from(y * WIDTH + x).expect("inside the cell");
    let alpha: Vec<u8> = (0..at(0, HEIGHT))
        .map(|n| {
            if (n * 7 + n / 5) % 11 < 2 {
                u8::try_from(40 + n * 13 % 200).expect("a byte")
            } else {
                0
            }
        })
        .collect();
    let mut pixels = vec![0_u8; alpha.len() * 4];
    for (n, value) in alpha.iter().enumerate() {
        pixels[n * 4 + 3] = *value;
    }
    let halo = Some(Color {
        rgb: 0x20_40_60,
        opacity: 0.9,
    });
    ring(sheet.placed(), halo, &mut pixels, 52);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let mut most = 0_u8;
            for dy in -2..=2_i32 {
                for dx in -2..=2_i32 {
                    let (nx, ny) = (x + dx, y + dy);
                    let corner = dx.abs() == 2 && dy.abs() == 2;
                    if !corner && (0..WIDTH).contains(&nx) && (0..HEIGHT).contains(&ny) {
                        most = most.max(alpha[at(nx, ny)]);
                    }
                }
            }
            let ink = alpha[at(x, y)];
            let under = f32::from(most) * f32::from(255 - ink) / 255.0;
            let expected = format!("{:.0}", under.round());
            let [red, drawn] = [2, 3].map(|n| pixels[at(x, y) * 4 + n]);
            assert_eq!((red.to_string(), drawn), (expected, ink), "pixel {x},{y}");
        }
    }
}
