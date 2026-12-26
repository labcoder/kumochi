//! The screen surface: its stamp, what it admits, its dressing, its placement and its stored form.
use kumochi_scene::{
    Admission, Begin, Budget, ErrorCode, Frame, GlobalBudget, Op, Record, SceneState, SceneView,
    Step, StepError, WireId,
    display::{Item, MeasureError, Paint, PaintWork, Prim, TextMeasure, TextStyle},
    geom::{Affine, Rect, Vec2},
    layout::{LayoutState, PrepareError, PrepareInput, PreparedStep, SurfaceGeometry, prepare},
    limits::{MAX_SCREEN_MARKS, MAX_SPOTLIGHT_DIM},
    motion::synthetic_duration_ms,
    parse_draw_record, parse_screen_draw_record,
    record::{ScreenDisplay, Surface},
    screen::{self, LABEL_GAP, MARK_RGB, PLACEHOLDER_BOX, SPOTLIGHT_RGB},
    text::Bounded,
    theme::Theme,
};
use serde_json::{Value, json};
use std::sync::{Arc, atomic::AtomicBool};

const DISPLAY: ScreenDisplay = ScreenDisplay {
    origin: [0, 0],
    size: [2560, 1440],
    dpi: 96,
};
const PICTURE: [u32; 2] = [1280, 720];

/// Eight pixels a character and ten high, or 400 high for a text that starts `tall`.
struct Measure;
impl TextMeasure for Measure {
    fn measure(
        &mut self,
        text: &str,
        _: TextStyle,
        _: Option<f32>,
    ) -> Result<[f32; 2], MeasureError> {
        let chars = u16::try_from(text.chars().count()).expect("fixture text");
        let height = if text.starts_with("tall") {
            400.0
        } else {
            10.0
        };
        Ok([f32::from(chars) * 8.0, height])
    }
}

fn record(value: &Value) -> Result<Record, StepError> {
    parse_screen_draw_record(&serde_json::to_vec(value).expect("fixture JSON"))
}
fn model_header() -> Begin {
    let Ok(Record::Begin(begin)) =
        record(&json!({"begin":{"scene":"marks","surface":"screen","alt":""}}))
    else {
        panic!("screen header");
    };
    begin
}
fn header() -> Begin {
    let mut begin = model_header();
    screen::stamp(&mut begin, PICTURE, DISPLAY).expect("stamped");
    begin
}
fn step(put: &Value) -> Step {
    let Ok(Record::Step(step)) = record(&json!({"step":{"id":"s","put":put}})) else {
        panic!("screen step");
    };
    step
}
fn id(value: &str) -> WireId {
    value.to_owned().try_into().expect("fixture id")
}
fn refusal(put: &Value) -> (String, ErrorCode) {
    let scene = SceneState::begin(header()).expect("scene");
    let error = scene
        .admit(&step(put), &GlobalBudget::default())
        .expect_err("refused");
    (error.path.as_str().to_owned(), error.code)
}
fn prepared(steps: &[Value]) -> Result<PreparedStep, PrepareError> {
    prepared_on(header(), steps)
}
#[expect(
    clippy::panic_in_result_fn,
    reason = "fixture steps always parse and admit; only preparation's result is under test"
)]
fn prepared_on(begin: Begin, steps: &[Value]) -> Result<PreparedStep, PrepareError> {
    let mut scene = SceneState::begin(begin).expect("scene");
    let mut budget = GlobalBudget::default();
    let mut layout = LayoutState::new(&scene);
    let mut last = None;
    for (index, put) in steps.iter().enumerate() {
        let mut body = if put.is_array() {
            json!({"put":put})
        } else {
            put.clone()
        };
        body["id"] = json!(format!("s{index}"));
        let value = json!({"step":body});
        let Ok(Record::Step(step)) = record(&value) else {
            panic!("screen step");
        };
        let Admission::New(candidate) = scene.admit(&step, &budget).expect("admitted") else {
            panic!("new step");
        };
        let committed = scene.commit(candidate, &mut budget).expect("committed");
        let input = PrepareInput::new(
            committed.preparation,
            layout.clone(),
            SurfaceGeometry::Overlay {
                default_canvas: [960.0, 600.0],
            },
            Arc::new(Theme::default()),
        )
        .map_err(|(error, _)| error)?;
        let result = prepare(
            input.reporting_cuts(),
            &mut Measure,
            &AtomicBool::new(false),
        )?;
        layout = result.after.clone();
        last = Some(result);
    }
    Ok(last.expect("at least one step"))
}
fn item(result: &PreparedStep, name: &str) -> Item {
    let handle = result.after.handle(&id(name)).expect("placed");
    result
        .after
        .items()
        .into_iter()
        .find(|item| item.handle == handle)
        .expect("item")
}
type Drawn = (Rect, f32, Option<Paint>, Option<(Paint, f32)>);
fn rects(item: &Item) -> Vec<Drawn> {
    item.primitives
        .iter()
        .filter_map(|primitive| match primitive {
            Prim::Rect {
                rect,
                radius,
                fill,
                border,
            } => Some((*rect, *radius, *fill, *border)),
            _ => None,
        })
        .collect()
}
fn near(actual: Rect, expected: [f32; 4]) -> bool {
    let got = [
        actual.origin.x,
        actual.origin.y,
        actual.size.x,
        actual.size.y,
    ];
    got.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-3)
}
fn outline(drawn: &[Drawn], rgb: u32) -> Drawn {
    drawn
        .iter()
        .copied()
        .find(|(_, _, _, border)| border.is_some_and(|(paint, _)| paint.rgb.get() == rgb))
        .expect("colored outline")
}

fn inside(inner: Rect, outer: Rect) -> bool {
    inner.origin.x >= outer.origin.x
        && inner.origin.y >= outer.origin.y
        && inner.max().x <= outer.max().x
        && inner.max().y <= outer.max().y
}

fn canvas() -> Rect {
    rect([0.0, 0.0, 1280.0, 720.0])
}

fn save_label(result: &PreparedStep) -> Rect {
    let label = item(result, "c");
    assert!(
        label
            .primitives
            .iter()
            .any(|prim| matches!(prim, Prim::Text { text, .. } if text.as_str() == "Save")),
        "the Save label paints its text"
    );
    assert!(inside(label.bounds, canvas()), "label stays on the picture");
    label.bounds
}

fn rect(value: [f32; 4]) -> Rect {
    Rect {
        origin: Vec2::new(value[0], value[1]),
        size: Vec2::new(value[2], value[3]),
    }
}
/// Whether every point of `target` lies inside the hole of a rounded outline.
fn clears(target: Rect, outline: Drawn) -> bool {
    let (outer, radius, _, border) = outline;
    let width = border.expect("an outline").1;
    let hole = Rect {
        origin: outer.origin + Vec2::new(width, width),
        size: outer.size - Vec2::new(width * 2.0, width * 2.0),
    };
    let inner = radius - width;
    [
        target.origin,
        target.max(),
        Vec2::new(target.origin.x, target.max().y),
        Vec2::new(target.max().x, target.origin.y),
    ]
    .into_iter()
    .all(|corner| {
        let core = Vec2::new(
            corner
                .x
                .min(hole.max().x - inner)
                .max(hole.origin.x + inner),
            corner
                .y
                .min(hole.max().y - inner)
                .max(hole.origin.y + inner),
        );
        (corner.x - core.x).hypot(corner.y - core.y) <= inner + 1e-3
    })
}

#[test]
fn a_screen_header_carries_the_brains_stamp_and_only_a_screen_header_may() {
    let unstamped = SceneState::begin(model_header()).expect_err("no stamp");
    assert_eq!(
        (unstamped.path.as_str(), unstamped.code),
        ("display", ErrorCode::Unsupported)
    );
    let Ok(Record::Begin(mut overlay)) = record(&json!({"begin":{"scene":"o","alt":""}})) else {
        panic!("overlay header");
    };
    let json = serde_json::to_string(&overlay).expect("overlay JSON");
    assert_eq!(
        json,
        r#"{"v":1,"scene":"o","surface":"overlay","size":null,"title":null,"alt":"","others":"clear"}"#
    );
    assert_eq!(
        serde_json::from_str::<Begin>(&json).ok(),
        Some(overlay.clone())
    );
    overlay.display = Some(DISPLAY);
    let misplaced = SceneState::begin(overlay).expect_err("stamp on an overlay");
    assert_eq!(
        (misplaced.path.as_str(), misplaced.code),
        ("display", ErrorCode::Unsupported)
    );
    let stamped = header();
    assert_eq!(
        stamped.size.map(|size| size.map(f32::from)),
        Some([1280.0, 720.0])
    );
    assert_eq!(stamped.display, Some(DISPLAY));
    let json = serde_json::to_string(&stamped).expect("stamped JSON");
    assert_eq!(
        serde_json::from_str::<Value>(&json).expect("stamped JSON")["display"],
        json!({"origin":[0,0],"size":[2560,1440],"dpi":96})
    );
    assert_eq!(
        serde_json::from_str::<Begin>(&json).ok(),
        Some(stamped.clone())
    );
    SceneState::begin(stamped).expect("a stamped screen scene");
}

#[test]
fn the_model_may_write_the_pictures_size_but_never_another_or_the_display() {
    let mut same =
        record(&json!({"begin":{"scene":"m","surface":"screen","alt":"","size":[1280,720]}}));
    let Ok(Record::Begin(begin)) = &mut same else {
        panic!("header with size");
    };
    screen::stamp(begin, PICTURE, DISPLAY).expect("the picture's own size");
    let Ok(Record::Begin(mut other)) =
        record(&json!({"begin":{"scene":"m","surface":"screen","alt":"","size":[1280,721]}}))
    else {
        panic!("header with size");
    };
    let error = screen::stamp(&mut other, PICTURE, DISPLAY).expect_err("another size");
    assert_eq!(
        (error.path.as_str(), error.code),
        ("size", ErrorCode::SizeNotPicture)
    );
    let written = json!({"begin":{"scene":"m","surface":"screen","alt":"",
        "display":{"origin":[0,0],"size":[2560,1440],"dpi":96}}});
    for error in [
        record(&written).expect_err("screen parse"),
        parse_draw_record(&serde_json::to_vec(&written).expect("JSON")).expect_err("draw parse"),
    ] {
        assert_eq!(
            (error.path.as_str(), error.code),
            ("display", ErrorCode::Unsupported)
        );
    }
    let Ok(Record::Begin(mut overlay)) = record(&json!({"begin":{"scene":"o","alt":""}})) else {
        panic!("overlay header");
    };
    let error = screen::stamp(&mut overlay, PICTURE, DISPLAY).expect_err("an overlay");
    assert_eq!(
        (error.path.as_str(), error.code),
        ("surface", ErrorCode::Unsupported)
    );
    let mut stamped = header();
    let error = screen::stamp(&mut stamped, PICTURE, DISPLAY).expect_err("stamped twice");
    assert_eq!(
        (error.path.as_str(), error.code),
        ("display", ErrorCode::Unsupported)
    );
}

#[test]
fn draw_still_refuses_the_screen_surface_and_box_targets_and_does_not_offer_them() {
    let begin = br#"{"begin":{"scene":"m","surface":"screen","alt":""}}"#;
    let error = parse_draw_record(begin).expect_err("dormant surface");
    assert_eq!(
        (error.path.as_str(), error.code),
        ("surface", ErrorCode::Unsupported)
    );
    let boxed =
        br#"{"step":{"id":"s","put":[{"highlight":{"id":"h","target":{"box":[1,2,3,4]}}}]}}"#;
    let error = parse_draw_record(boxed).expect_err("dormant box");
    assert_eq!(
        (error.path.as_str(), error.code),
        ("put[0].target", ErrorCode::Unsupported)
    );
    let offered = |schema: &Value| {
        let targets = schema["$defs"]["Target"]["anyOf"]
            .as_array()
            .expect("targets");
        let ops = schema["$defs"]["Op"]["oneOf"].as_array().expect("ops");
        (
            schema["$defs"]["Surface"].to_string().contains("screen"),
            targets
                .iter()
                .any(|target| !target["properties"]["box"].is_null()),
            schema.to_string().contains("display"),
            ops.iter()
                .filter(|op| {
                    !op["properties"]["line"].is_null() || !op["properties"]["arrow"].is_null()
                })
                .count(),
        )
    };
    assert_eq!(
        offered(&kumochi_scene::draw_schema()),
        (false, false, false, 2)
    );
    assert_eq!(
        offered(&kumochi_scene::screen_draw_schema()),
        (true, true, false, 0)
    );
}

#[test]
fn the_screen_surface_admits_only_marks_that_never_cover_their_target() {
    let target = json!({"box":[10,10,20,20]});
    for (put, path) in [
        (
            json!([{"text":{"id":"t","at":[10,10],"text":"hi"}}]),
            "put[0]",
        ),
        (
            json!([{"shape":{"id":"s","kind":"rect","box":[0,0,10,10]}}]),
            "put[0]",
        ),
        (json!([{"path":{"id":"p","d":"M0 0 L10 10"}}]), "put[0]"),
        (json!([{"diagram":{"id":"d"}}]), "put[0]"),
        (
            json!([{"highlight":{"id":"h","target":[10,10]}}]),
            "put[0].target",
        ),
        (
            json!([{"highlight":{"id":"h","in":"x","target":target}}]),
            "put[0].in",
        ),
        (
            json!([{"callout":{"id":"c","target":target,"text":"a","at":[50,50]}}]),
            "put[0].at",
        ),
        (
            json!([{"callout":{"id":"c","target":[1,1],"text":"a"}}]),
            "put[0].target",
        ),
        (
            json!([{"line":{"id":"l","from":{"ref":"a"},"to":{"ref":"b"}}}]),
            "put[0]",
        ),
        (
            json!([{"arrow":{"id":"a","from":{"ref":"a"},"to":{"ref":"b"}}}]),
            "put[0]",
        ),
    ] {
        assert_eq!(
            refusal(&put),
            (path.to_owned(), ErrorCode::Unsupported),
            "{path}"
        );
    }
    let Ok(Record::Step(set)) =
        record(&json!({"step":{"id":"s","set":[{"target":"h","color":"red"}]}}))
    else {
        panic!("set step");
    };
    let error = SceneState::begin(header())
        .expect("scene")
        .admit(&set, &GlobalBudget::default())
        .expect_err("set refused");
    assert_eq!(
        (error.path.as_str(), error.code),
        ("set", ErrorCode::Unsupported)
    );
}

#[test]
fn a_box_must_be_non_empty_and_inside_the_picture() {
    for empty in [json!([0, 0, 0, 10]), json!([0, 0, 10, -1])] {
        let error = record(
            &json!({"step":{"id":"s","put":[{"highlight":{"id":"h","target":{"box":empty}}}]}}),
        )
        .expect_err("empty box");
        assert_eq!(error.code, ErrorCode::OutOfRange);
    }
    for outside in [[-1, 0, 10, 10], [1271, 0, 10, 10], [0, 711, 10, 10]] {
        assert_eq!(
            refusal(&json!([{"highlight":{"id":"h","target":{"box":outside}}}])),
            ("put[0].target".to_owned(), ErrorCode::OutOfRange)
        );
    }
    let edge = step(&json!([{"highlight":{"id":"h","target":{"box":[1270,710,10,10]}}}]));
    SceneState::begin(header())
        .expect("scene")
        .admit(&edge, &GlobalBudget::default())
        .expect("a box touching the picture's corner");
}

#[test]
fn a_label_is_one_line_of_at_most_its_cap_and_the_refusal_states_the_cap() {
    let label =
        |text: &str| json!([{"callout":{"id":"c","target":{"box":[10,10,20,20]},"text":text}}]);
    let longest = "a".repeat(24);
    SceneState::begin(header())
        .expect("scene")
        .admit(&step(&label(&longest)), &GlobalBudget::default())
        .expect("24 characters");
    for text in ["a".repeat(25), "two\nlines".to_owned()] {
        assert_eq!(
            refusal(&label(&text)),
            ("put[0].text".to_owned(), ErrorCode::LabelTooLong)
        );
    }
    assert!(
        ErrorCode::LabelTooLong
            .to_string()
            .contains("at most 24 characters")
    );
}

#[test]
fn screen_labels_refuse_hidden_formatting_and_line_separators_at_admission() {
    let scene = SceneState::begin(header()).expect("scene");
    let budget = GlobalBudget::default();
    let controls = [
        '\u{ad}',
        '\u{34f}',
        '\u{61c}',
        '\u{115f}',
        '\u{1160}',
        '\u{17b4}',
        '\u{17b5}',
        '\u{180e}',
        '\u{200b}',
        '\u{200c}',
        '\u{200d}',
        '\u{200e}',
        '\u{200f}',
        '\u{2028}',
        '\u{2029}',
        '\u{202a}',
        '\u{202b}',
        '\u{202c}',
        '\u{202d}',
        '\u{202e}',
        '\u{2060}',
        '\u{2061}',
        '\u{2064}',
        '\u{2065}',
        '\u{2066}',
        '\u{2067}',
        '\u{2068}',
        '\u{2069}',
        '\u{206a}',
        '\u{206f}',
        '\u{3164}',
        '\u{feff}',
        '\u{ffa0}',
        '\u{fff0}',
        '\u{fff8}',
        '\u{1bca0}',
        '\u{1bca3}',
        '\u{1d173}',
        '\u{1d17a}',
        '\u{e0000}',
        '\u{e0001}',
        '\u{e0020}',
        '\u{e0061}',
        '\u{e007f}',
        '\u{e00ff}',
        '\u{e01f0}',
        '\u{e0fff}',
    ];
    let missing: Vec<_> = controls
        .into_iter()
        .chain('\u{fff9}'..='\u{fffb}')
        .chain('\u{13430}'..='\u{13442}')
        .filter_map(|control| {
            let text = format!("a{control}b");
            let parsed =
                step(&json!([{"callout":{"id":"c","target":{"box":[10,10,20,20]},"text":text}}]));
            let refused = scene.admit(&parsed, &budget).err().is_some_and(|error| {
                error.path.as_str() == "put[0].text" && error.code == ErrorCode::LabelTooLong
            });
            (!refused).then_some(u32::from(control))
        })
        .collect();
    assert!(
        missing.is_empty(),
        "wrong or missing refusals: {missing:X?}"
    );
    assert_eq!(
        ErrorCode::LabelTooLong.to_string(),
        "scene.LabelTooLong: a label on the screen is one line of at most 24 characters, without hidden formatting controls"
    );
}

#[test]
fn screen_labels_admit_writing_marks_and_variation_selectors() {
    let scene = SceneState::begin(header()).expect("scene");
    let budget = GlobalBudget::default();
    for text in [
        "Cafe\u{301}",
        "שָׁלוֹם",
        "عَرَبِيّ",
        "हिन्दी",
        "☀\u{fe0f}",
        "ᠠ\u{180b}\u{180d}\u{180f}",
        "禰\u{e0100}\u{e01ef}",
        "\u{600}١\u{601}٢\u{602}٣\u{603}٤\u{604}٥\u{605}٦",
        "\u{6dd}١\u{8e2}٢\u{890}٣\u{891}٤",
        "\u{110bd}\u{11066}\u{110cd}\u{11067}",
        "\u{70f}ܐܒ",
    ] {
        let parsed =
            step(&json!([{"callout":{"id":"c","target":{"box":[10,10,20,20]},"text":text}}]));
        assert!(matches!(
            scene.admit(&parsed, &budget).expect("valid label"),
            Admission::New(_)
        ));
    }
}

#[test]
fn screen_labels_refuse_a_joined_emoji_before_commit_but_overlays_admit_it() {
    let text = "👩\u{200d}💻";
    let mut overlay_header = model_header();
    overlay_header.surface = Surface::Overlay;
    let overlay = SceneState::begin(overlay_header).expect("overlay");
    let ordinary = json!({"step":{"id":"overlay","put":[
        {"text":{"id":"anchor","text":"Anchor","at":[0,0]}},
        {"callout":{"id":"label","target":{"ref":"anchor"},"text":text}}
    ]}});
    let bytes = serde_json::to_vec(&ordinary).expect("fixture JSON");
    let Record::Step(ordinary) = parse_draw_record(&bytes).expect("ordinary draw record") else {
        panic!("ordinary draw step");
    };
    let mut budget = GlobalBudget::default();
    assert!(matches!(
        overlay.admit(&ordinary, &budget).expect("ordinary label"),
        Admission::New(_)
    ));

    let mut scene = SceneState::begin(header()).expect("screen");
    let first = step(&json!([{"highlight":{"id":"first","target":{"box":[10,10,20,20]}}}]));
    let Admission::New(first) = scene.admit(&first, &budget).expect("first admitted") else {
        panic!("first step");
    };
    scene.commit(first, &mut budget).expect("first committed");
    let mut later = step(&json!([
        {"highlight":{"id":"later","target":{"box":[30,30,20,20]}}},
        {"callout":{"id":"label","target":{"box":[30,30,20,20]},"text":text}}
    ]));
    later.id = id("bad");
    let error = scene
        .admit(&later, &budget)
        .expect_err("screen label refused");
    assert_eq!(
        (error.path.as_str(), error.code),
        ("put[1].text", ErrorCode::LabelTooLong)
    );
    assert_eq!(scene.committed(), 1);
    assert!(scene.handle(&id("first")).is_some());
    assert_eq!(scene.handle(&id("later")), None);
    assert_eq!(scene.handle(&id("label")), None);
}

#[test]
fn a_cut_callout_laid_out_again_for_a_new_mark_cuts_only_its_own_step() {
    let callout = json!([{"callout":{"id":"c","target":{"box":[10,10,20,20]},"text":"tall"}}]);
    let mark = json!([{"highlight":{"id":"h","target":{"box":[100,100,40,20]},"style":"box"}}]);
    let own = prepared(std::slice::from_ref(&callout)).expect("prepared");
    let next = prepared(&[callout, mark]).expect("prepared");
    let laid_out_again = next
        .display
        .items
        .iter()
        .any(|drawn| next.after.handle(&id("c")) == Some(drawn.handle));
    assert_eq!(
        (own.labels_cut, laid_out_again, next.labels_cut),
        (true, true, false)
    );
}

#[test]
fn a_box_mark_is_a_two_tone_outline_outside_the_padded_box_in_logical_pixels() {
    let result = prepared(&[json!([
        {"highlight":{"id":"h","target":{"box":[100,100,40,20]},"style":"box"}},
        {"callout":{"id":"c","target":{"box":[100,100,40,20]},"text":"a"}}
    ])])
    .expect("prepared");
    assert_eq!(
        [item(&result, "h").halo, item(&result, "c").halo],
        [false; 2],
        "screen chrome carries its own edge and takes no halo"
    );
    let drawn = rects(&item(&result, "h"));
    let padded = rect([98.0, 98.0, 44.0, 24.0]);
    let white = outline(&drawn, 0x00FF_FFFF);
    let purple = outline(&drawn, MARK_RGB);
    for layer in [white, purple] {
        assert!(
            layer.1 > 0.0 && layer.2.is_none() && clears(padded, layer),
            "the rounded outline must leave the padded target clear"
        );
    }
    let (paint, width) = white.3.expect("white edge");
    assert_eq!(
        (paint.opacity.to_bits(), (width * 2.0).to_bits()),
        (1.0_f32.to_bits(), 4.0_f32.to_bits())
    );
    let (paint, width) = purple.3.expect("purple stroke");
    assert_eq!(
        (paint.opacity.to_bits(), (width * 2.0).to_bits()),
        (1.0_f32.to_bits(), 2.0_f32.to_bits())
    );
    for edge in [
        purple.0.origin.x - white.0.origin.x,
        purple.0.origin.y - white.0.origin.y,
        white.0.max().x - purple.0.max().x,
        white.0.max().y - purple.0.max().y,
    ] {
        assert!(
            (edge * 2.0 - 1.0).abs() < 1e-3,
            "one logical pixel of white surrounds the purple"
        );
    }
}

#[test]
fn rings_underlines_markers_and_spotlights_keep_their_numbers() {
    let mark = |style: &str| {
        let result = prepared(&[
            json!([{"highlight":{"id":"h","target":{"box":[100,100,40,20]},"style":style}}]),
        ])
        .expect("prepared");
        rects(&item(&result, "h"))
    };
    let ring = mark("ring");
    assert!(
        near(ring[0].0, [91.029_44, 91.029_44, 57.941_12, 37.941_12]),
        "{:?}",
        ring[0].0
    );
    assert!((ring[0].1 - 18.970_56).abs() < 1e-3, "a loop: round ends");
    // At two logical pixels a canvas unit: an underline 2 px below the thing, as wide as it.
    let underline = mark("underline");
    assert!(near(underline[0].0, [100.0, 121.0, 40.0, 2.0]));
    assert!(near(underline[1].0, [100.5, 121.5, 39.0, 1.0]));
    assert_eq!((underline[0].1, underline[1].1), (1.0, 0.5));
    // A marker is violet at 28% over the thing plus 2 px, corners 3, with no edge.
    let marker = mark("marker");
    assert_eq!(marker.len(), 1);
    assert!(near(marker[0].0, [99.0, 99.0, 42.0, 22.0]));
    assert_eq!(
        (
            marker[0].1,
            marker[0].2.map(|paint| (paint.rgb.get(), paint.opacity)),
            marker[0].3
        ),
        (1.5, Some((MARK_RGB, 0.28)), None)
    );
    // A spotlight's hole is 6 px outside the thing with corners of 8 px. Its outline's inner edge
    // grows by 8(1 − 1/√2) ≈ 2.34 px more, to ≈ 8.34 px out, and its 4 px outline lies outside
    // that, to ≈ 12.34 px: 6.17 canvas units.
    let spotlight = mark("spotlight");
    let ring = outline(&spotlight, 0x00FF_FFFF);
    assert!(
        near(ring.0, [93.828_43, 93.828_43, 52.343_15, 32.343_15]),
        "{:?}",
        ring.0
    );
    assert!((ring.1 - 6.0).abs() < 1e-3, "{}", ring.1);
    let dims: Vec<_> = spotlight.iter().filter(|drawn| drawn.3.is_none()).collect();
    assert_eq!(dims.len(), 4);
    for dim in dims {
        let paint = dim.2.expect("dimming");
        assert_eq!(
            (paint.rgb.get(), paint.opacity),
            (SPOTLIGHT_RGB, MAX_SPOTLIGHT_DIM)
        );
    }
}

/// Everything a mark draws, as rects: a stroke's points grown by half its width.
fn extents(item: &Item) -> Vec<Rect> {
    let around = |points: &[Vec2], half: f32| {
        let (mut low, mut high) = (points[0], points[0]);
        for point in points {
            low = Vec2::new(low.x.min(point.x), low.y.min(point.y));
            high = Vec2::new(high.x.max(point.x), high.y.max(point.y));
        }
        Rect {
            origin: low - Vec2::new(half, half),
            size: high - low + Vec2::new(half * 2.0, half * 2.0),
        }
    };
    item.primitives
        .iter()
        .map(|primitive| match primitive {
            Prim::Rect { rect, .. } => *rect,
            Prim::Fill { points, .. } => around(points, 0.0),
            Prim::Line { points, width, .. } => around(points, width * 0.5),
            Prim::Text { .. } => panic!("a highlight writes no text"),
        })
        .collect()
}

/// Every style keeps off its thing's padded box: a box's, ring's or spotlight's outline at its
/// stroke's inner edge, corners included, and an arrow's tail and head whole. A spotlight's scrim
/// lies outside its outline. A marker's wash is the one mark the design lays over its thing.
#[test]
fn no_mark_ever_covers_its_target_whatever_its_shape_or_pad() {
    for target in [
        [600.0, 300.0, 4.0, 4.0],
        [100.0, 100.0, 400.0, 12.0],
        [200.0, 200.0, 300.0, 200.0],
    ] {
        for pad in [None, Some(0.1)] {
            for (style, default) in [
                ("box", 2.0),
                ("ring", 2.0),
                ("spotlight", 3.0),
                ("arrow", 2.0),
            ] {
                let mut highlight = json!({"id":"h","target":{"box":target},"style":style});
                if let Some(pad) = pad {
                    highlight["pad"] = json!(pad);
                }
                let padded = rect(target);
                let by = pad.unwrap_or(default);
                let padded = Rect {
                    origin: padded.origin - Vec2::new(by, by),
                    size: padded.size + Vec2::new(by * 2.0, by * 2.0),
                };
                let result = prepared(&[json!([{ "highlight": highlight }])]).expect("prepared");
                let mark = item(&result, "h");
                if style == "arrow" {
                    let drawn = extents(&mark);
                    assert_eq!(drawn.len(), 4, "two tones of a tail and a head");
                    for extent in drawn {
                        assert!(!extent.intersects(padded), "{style} {target:?} {pad:?}");
                    }
                    continue;
                }
                let outlines: Vec<_> = rects(&mark)
                    .into_iter()
                    .filter(|drawn| drawn.3.is_some())
                    .collect();
                assert_eq!(outlines.len(), 2);
                for outline in &outlines {
                    assert!(clears(padded, *outline), "{style} {target:?} {pad:?}");
                }
                for scrim in rects(&mark).into_iter().filter(|drawn| drawn.3.is_none()) {
                    assert!(!scrim.0.intersects(outlines[0].0), "{target:?} {pad:?}");
                }
            }
            let mut underline = json!({"id":"h","target":{"box":target},"style":"underline"});
            if let Some(pad) = pad {
                underline["pad"] = json!(pad);
            }
            let result = prepared(&[json!([{ "highlight": underline }])]).expect("prepared");
            let bar = item(&result, "h");
            let bottom = target[1] + target[3];
            assert!(!bar.primitives.is_empty(), "the underline is shown");
            assert!(
                bar.primitives.iter().all(|primitive| match primitive {
                    Prim::Rect { rect, .. } =>
                        rect.origin.y > bottom && rect.size.y > 0.0 && rect.size.x > 0.0,
                    Prim::Fill { points, .. } =>
                        points.len() >= 3 && points.iter().all(|point| point.y > bottom),
                    Prim::Line { points, width, .. } =>
                        points.len() >= 2
                            && *width > 0.0
                            && points.iter().all(|point| point.y - width * 0.5 > bottom),
                    Prim::Text { origin, .. } => origin.y > bottom,
                }),
                "the underline must stay wholly below its words"
            );
        }
    }
}

#[test]
fn a_label_sits_on_the_named_side_outside_its_mark_or_the_next_free_side() {
    let label = |target: [u32; 4], side: &str, others: Value| {
        prepared(&[
            others,
            json!([{"callout":{"id":"c","target":{"box":target},"text":"Save","side":side}}]),
        ])
        .expect("prepared")
    };
    let marks = |target: [u32; 4]| json!([{"highlight":{"id":"h","target":{"box":target}}}]);
    let target = [600, 300, 80, 40];
    let top = label(target, "top", marks(target));
    let gap = LABEL_GAP * 0.5;
    assert!((item(&top, "h").bounds.origin.y - save_label(&top).max().y - gap).abs() < 1e-3);
    let left = label(target, "left", marks(target));
    assert!((item(&left, "h").bounds.origin.x - save_label(&left).max().x - gap).abs() < 1e-3);

    let target = [600, 2, 80, 40];
    let alternate = label(target, "top", marks(target));
    let bounds = save_label(&alternate);
    let own = item(&alternate, "h").bounds;
    assert!(
        own.origin.y < 0.0,
        "no top placement fits inside the picture"
    );
    assert!(!bounds.intersects(own) && bounds.origin.y > own.origin.y);

    let blocked = json!([
        {"highlight":{"id":"h","target":{"box":target}}},
        {"highlight":{"id":"k","target":{"box":[600,50,80,20]}}}
    ]);
    let result = label(target, "top", blocked);
    let bounds = save_label(&result);
    for mark in ["h", "k"] {
        assert!(
            !bounds.intersects(item(&result, mark).bounds),
            "alternate side clears {mark}"
        );
    }
    assert!(bounds.origin.y > item(&result, "h").bounds.origin.y);
}

#[test]
fn a_label_on_a_looped_mark_s_own_box_sits_beside_the_mark() {
    let result = prepared(&[json!([
        {"highlight":{"id":"h","target":{"box":[100,100,200,20]},"style":"box"}},
        {"callout":{"id":"c","target":{"box":[100,100,200,20]},"text":"Save"}}
    ])])
    .expect("prepared");
    // The round-ended outline reaches 8.97 units out (pad 2, the radius's growth 4.97, outline
    // 2), past the label's fixed 7; the label keeps its 3-unit gap from the outline instead.
    let top = item(&result, "c").bounds;
    assert!(near(top, [180.0, 73.029, 40.0, 15.0]), "{top:?}");
}

#[test]
fn a_label_keeps_off_every_mark_of_its_step_and_moves_off_a_later_one() {
    let callout = json!({"callout":{"id":"c","target":{"box":[600,300,80,40]},"text":"Save"}});
    // Its round-ended outline reaches 6.9 units out, onto the top label; the box itself doesn't.
    let mark = json!({"highlight":{"id":"h","target":{"box":[610,262,60,10]},"style":"box"}});
    let other = json!({"callout":{"id":"d","target":{"box":[610,270,60,10]},"text":"Here"}});
    let far = json!({"highlight":{"id":"f","target":{"box":[10,10,20,20]}}});
    let alone = save_label(&prepared(&[json!([callout])]).expect("prepared"));
    assert!(
        alone.max().y < 300.0,
        "the unblocked label sits above its target"
    );
    let kept = save_label(&prepared(&[json!([callout]), json!([far])]).expect("prepared"));
    assert_eq!(kept, alone);
    for (steps, obstacle, target) in [
        (
            vec![json!([callout, mark])],
            "h",
            rect([610.0, 262.0, 60.0, 10.0]),
        ),
        (
            vec![json!([callout, other])],
            "d",
            rect([610.0, 270.0, 60.0, 10.0]),
        ),
        (
            vec![json!([callout]), json!([mark])],
            "h",
            rect([610.0, 262.0, 60.0, 10.0]),
        ),
    ] {
        let result = prepared(&steps).expect("prepared");
        let label = save_label(&result);
        let painted = item(&result, obstacle).bounds;
        assert!(
            alone.intersects(painted) || alone.intersects(target),
            "the obstacle blocks the original pose"
        );
        assert_ne!(label, alone);
        assert!(!label.intersects(painted) && !label.intersects(target));
        assert!(!label.intersects(rect([600.0, 300.0, 80.0, 40.0])));
    }
}

#[test]
fn an_earlier_label_with_no_side_left_sits_out_until_one_frees() {
    let callout = json!([{"callout":{"id":"c","target":{"box":[600,300,80,40]},"text":"Save"}}]);
    // The eight sides' labels: one row above, one below, and one each to the left and right.
    let fence = json!([
        {"highlight":{"id":"t","target":{"box":[550,270,180,10]}}},
        {"highlight":{"id":"b","target":{"box":[550,355,180,10]}}},
        {"highlight":{"id":"l","target":{"box":[560,315,10,10]}}},
        {"highlight":{"id":"r","target":{"box":[700,315,10,10]}}}
    ]);
    let fenced = prepared(&[callout.clone(), fence.clone()]).expect("the fencing step stands");
    assert!(
        item(&fenced, "c").primitives.is_empty(),
        "the label sits out"
    );
    let freed =
        prepared(&[callout.clone(), fence.clone(), json!({"remove":["t"]})]).expect("prepared");
    let unfenced = prepared(std::slice::from_ref(&callout)).expect("prepared without fences");
    let label = save_label(&freed);
    assert!(label.max().y < 300.0, "the earlier label returns on top");
    for mark in ["b", "l", "r"] {
        assert!(!label.intersects(item(&freed, mark).bounds));
    }
    assert_eq!(
        label,
        save_label(&unfenced),
        "the earlier label returns to its open placement"
    );
    // c sat out at its old centre (640, 285.5), which d's named side covers.
    let later = json!({"remove":["t"],"put":[
        {"callout":{"id":"d","target":{"box":[610,255,60,10]},"text":"Open","side":"bottom"}}
    ]});
    let alone =
        prepared(&[fence.clone(), later.clone()]).expect("prepared without the earlier label");
    let result = prepared(&[callout, fence, later]).expect("prepared");
    let label = item(&result, "d");
    assert!(
        label
            .primitives
            .iter()
            .any(|prim| matches!(prim, Prim::Text { text, .. } if text.as_str() == "Open")),
        "the later label is visible"
    );
    assert_eq!(
        label.bounds,
        item(&alone, "d").bounds,
        "the hidden label doesn't reserve space"
    );
}

/// A scene of `first`'s step, committed, and the refusal of `then` as its next step, if any.
fn after(first: &Value, then: &Value) -> Option<(String, ErrorCode)> {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let Admission::New(candidate) = scene.admit(&step(first), &budget).expect("first step") else {
        panic!("new step");
    };
    scene.commit(candidate, &mut budget).expect("committed");
    let Ok(Record::Step(next)) = record(&json!({"step":{"id":"t","put":then}})) else {
        panic!("screen step");
    };
    let refused = scene.admit(&next, &budget).err()?;
    Some((refused.path.as_str().to_owned(), refused.code))
}

/// A spotlight refuses every other highlight in its scene and still allows callouts, its own and
/// another thing's. Mutation: skip the spotlit check; refuse a callout beside a spotlight.
#[test]
fn a_spotlight_stands_alone_in_its_scene() {
    let spot = |id: &str, at: u32| json!({"highlight":{"id":id,"target":{"box":[at,10,20,20]},"style":"spotlight"}});
    let ring = |id: &str, at: u32| json!({"highlight":{"id":id,"target":{"box":[at,10,20,20]},"style":"ring"}});
    let label = json!({"callout":{"id":"c","target":{"box":[10,10,20,20]},"text":"Save"}});
    let refused = |put: &Value| {
        SceneState::begin(header())
            .expect("scene")
            .admit(&step(put), &GlobalBudget::default())
            .err()
            .map(|error| (error.path.as_str().to_owned(), error.code))
    };
    let unsupported = |path: &str| Some((path.to_owned(), ErrorCode::Unsupported));
    assert_eq!(refused(&json!([spot("a", 10), label])), None);
    assert_eq!(after(&json!([spot("a", 10)]), &json!([label])), None);
    let other = json!({"callout":{"id":"d","target":{"box":[70,10,20,20]},"text":"Open"}});
    assert_eq!(refused(&json!([spot("a", 10), other])), None);
    assert_eq!(after(&json!([spot("a", 10)]), &json!([other])), None);
    assert_eq!(
        refused(&json!([spot("a", 10), ring("b", 40)])),
        unsupported("put[1].style")
    );
    assert_eq!(
        refused(&json!([ring("b", 40), spot("a", 10)])),
        unsupported("put[1].style")
    );
    assert_eq!(
        refused(&json!([spot("a", 10), spot("b", 40)])),
        unsupported("put[1].style")
    );
    assert_eq!(
        after(&json!([ring("b", 40)]), &json!([spot("a", 10)])),
        unsupported("put[0].style")
    );
    assert_eq!(
        after(&json!([spot("a", 10)]), &json!([ring("b", 40)])),
        unsupported("put[0].style")
    );
}

/// Kumochi chooses the marks' colour: a written one is refused where it stands. Mutation: drop
/// the highlight's colour check.
#[test]
fn a_screen_mark_s_colour_is_refused_at_its_path() {
    let target = json!({"box":[10,10,20,20]});
    for (put, path) in [
        (
            json!([{"highlight":{"id":"h","target":target,"color":"red"}}]),
            "put[0].color",
        ),
        (
            json!([{"highlight":{"id":"h","target":target}},{"callout":{"id":"c","target":target,"text":"a","color":"blue"}}]),
            "put[1].color",
        ),
    ] {
        assert_eq!(
            refusal(&put),
            (path.to_owned(), ErrorCode::Unsupported),
            "{path}"
        );
    }
}

/// A screen scene puts at most twelve marks across its steps: the twelfth is admitted, and the
/// thirteenth is `OverBudget` at its own place. A `remove` gives no credit. Mutation: count the
/// cap with `>`; credit a removed mark.
#[test]
fn a_screen_scene_holds_twelve_marks() {
    assert_eq!(MAX_SCREEN_MARKS, 12);
    let marks = |count: usize, from: usize| -> Value {
        (from..from + count)
            .map(|index| {
                let at = 10 + index * 30;
                if index % 2 == 0 {
                    json!({"highlight":{"id":format!("h{index}"),"target":{"box":[at,10,20,20]}}})
                } else {
                    json!({"callout":{"id":format!("c{index}"),"target":{"box":[at,10,20,20]},"text":"a"}})
                }
            })
            .collect()
    };
    let over = Some((
        "put[12]".to_owned(),
        ErrorCode::OverBudget(Budget::ScreenMarks),
    ));
    let scene = || SceneState::begin(header()).expect("scene");
    let refused = |put: &Value| scene().admit(&step(put), &GlobalBudget::default()).err();
    assert!(refused(&marks(12, 0)).is_none(), "twelve in one step");
    let thirteen = refused(&marks(13, 0)).map(|error| (error.path.as_str().to_owned(), error.code));
    assert_eq!(thirteen, over);
    assert_eq!(after(&marks(7, 0), &marks(5, 7)), None);
    assert_eq!(
        after(&marks(7, 0), &marks(6, 7)),
        Some((
            "put[5]".to_owned(),
            ErrorCode::OverBudget(Budget::ScreenMarks)
        ))
    );
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let Admission::New(candidate) = scene.admit(&step(&marks(12, 0)), &budget).expect("twelve")
    else {
        panic!("new step");
    };
    scene.commit(candidate, &mut budget).expect("committed");
    let Ok(Record::Step(swap)) =
        record(&json!({"step":{"id":"t","remove":["h0"],"put":marks(1, 12)}}))
    else {
        panic!("screen step");
    };
    let refused = scene.admit(&swap, &budget).err();
    assert_eq!(
        refused.map(|error| (error.path.as_str().to_owned(), error.code)),
        Some((
            "put[0]".to_owned(),
            ErrorCode::OverBudget(Budget::ScreenMarks)
        ))
    );
}

/// The tip and the head's base of a screen arrow at `target` in a one-mark scene with `others`
/// boxed: the outermost point of its edge's head, and its tail's end.
fn arrow(target: [f32; 4], others: &[[f32; 4]]) -> Result<[Vec2; 2], PrepareError> {
    let mut put = vec![json!({"highlight":{"id":"h","target":{"box":target},"style":"arrow"}})];
    put.extend(others.iter().enumerate().map(|(index, other)| {
        json!({"highlight":{"id":format!("o{index}"),"target":{"box":other},"style":"box"}})
    }));
    let result = prepared(&[Value::Array(put)])?;
    let mark = item(&result, "h");
    let mut fills = mark
        .primitives
        .iter()
        .filter_map(|primitive| match primitive {
            Prim::Fill { points, .. } => Some(points[0]),
            _ => None,
        });
    let tip = fills.next().expect("an edge head");
    let bar = rects(&mark)[0].0;
    let tail = [
        Vec2::new(bar.origin.x, bar.center().y),
        Vec2::new(bar.max().x, bar.center().y),
        Vec2::new(bar.center().x, bar.origin.y),
        Vec2::new(bar.center().x, bar.max().y),
    ]
    .into_iter()
    .max_by(|a, b| {
        let far = |point: &Vec2| (point.x - tip.x).hypot(point.y - tip.y);
        far(a).total_cmp(&far(b))
    })
    .expect("a tail");
    Ok([tip, tail])
}

/// An arrow's tip stops 4 px (`MARK_PAD`) outside the padded box and its tail is 48 px long, from the
/// side with the most room: a thing flush with each edge of the picture gets it from the opposite
/// side. Mutation: aim from the side with the least room.
#[test]
fn an_arrow_points_at_its_thing_from_the_roomiest_side_a_pad_away() {
    for (target, tip, tail) in [
        ([0.0, 350.0, 40.0, 20.0], [44.0, 360.0], [68.0, 360.0]),
        (
            [1240.0, 350.0, 40.0, 20.0],
            [1236.0, 360.0],
            [1212.0, 360.0],
        ),
        ([620.0, 0.0, 40.0, 20.0], [640.0, 24.0], [640.0, 48.0]),
        ([620.0, 700.0, 40.0, 20.0], [640.0, 696.0], [640.0, 672.0]),
    ] {
        let [got_tip, got_tail] = arrow(target, &[]).expect("prepared");
        assert_eq!(
            [[got_tip.x, got_tip.y], [got_tail.x, got_tail.y]],
            [tip, tail],
            "{target:?}"
        );
    }
}

/// An arrow's tail never crosses another marked thing: it turns to the next side, and with no
/// side left it is `NoRoom` at its path. Mutation: drop the keep-out.
#[test]
fn an_arrow_keeps_off_other_marked_things_or_has_no_room() {
    let target = [600.0, 350.0, 40.0, 20.0];
    let [tip, _] = arrow(target, &[]).expect("prepared");
    assert_eq!(
        [tip.x, tip.y],
        [644.0, 360.0],
        "the right has the most room"
    );
    let [tip, _] = arrow(target, &[[660.0, 340.0, 100.0, 40.0]]).expect("prepared");
    assert_eq!(
        [tip.x, tip.y],
        [596.0, 360.0],
        "a box on the right sends it left"
    );
    let walled = [
        [660.0, 340.0, 100.0, 40.0],
        [520.0, 340.0, 60.0, 40.0],
        [560.0, 280.0, 120.0, 50.0],
        [560.0, 390.0, 120.0, 50.0],
    ];
    let error = arrow(target, &walled).expect_err("boxed in");
    let PrepareError::Layout(refusal) = &error else {
        panic!("{error:?}");
    };
    assert_eq!(
        (
            refusal.step.as_ref().map(WireId::as_str),
            refusal.path.as_str(),
            refusal.code
        ),
        (Some("s0"), "put[0].highlight", ErrorCode::NoRoom)
    );
    let error = arrow([0.0, 0.0, 1280.0, 720.0], &[]).expect_err("the whole picture");
    assert!(matches!(&error, PrepareError::Layout(refusal) if refusal.code == ErrorCode::NoRoom));
}

/// An arrow's violet head is 9 px long and reaches 5 px each side of its tail, at two logical
/// pixels a canvas unit. Mutation: a 4 px reach.
#[test]
fn an_arrow_head_reaches_five_pixels_each_side() {
    let result = prepared(&[json!([
        {"highlight":{"id":"h","target":{"box":[600,350,40,20]},"style":"arrow"}}
    ])])
    .expect("prepared");
    let head = item(&result, "h")
        .primitives
        .iter()
        .find_map(|primitive| match primitive {
            Prim::Fill { points, color } if color.rgb.get() == MARK_RGB => Some(Arc::clone(points)),
            _ => None,
        })
        .expect("a violet head");
    let reach: Vec<[f32; 2]> = head[1..]
        .iter()
        .map(|point| [(point.x - head[0].x).abs(), (point.y - head[0].y).abs()])
        .collect();
    assert_eq!(reach, [[4.5, 2.5], [4.5, 2.5]]);
}

/// An arrow keeps off a box marked in an earlier step as well as its own step's. Mutation: drop the
/// earlier steps' boxes from its keep-out.
#[test]
fn an_arrow_keeps_off_a_box_marked_in_an_earlier_step() {
    let result = prepared(&[
        json!([{"highlight":{"id":"o","target":{"box":[660,340,100,40]},"style":"box"}}]),
        json!([{"highlight":{"id":"h","target":{"box":[600,350,40,20]},"style":"arrow"}}]),
    ])
    .expect("prepared");
    let tip = item(&result, "h")
        .primitives
        .iter()
        .find_map(|primitive| match primitive {
            Prim::Fill { points, .. } => Some(points[0]),
            _ => None,
        })
        .expect("a head");
    assert_eq!(
        [tip.x, tip.y],
        [596.0, 360.0],
        "the box on the right sends it left"
    );
}

/// An arrow keeps its place, so a later mark whose box meets its drawn bounds has no room. The
/// arrow at x 100..140 points from the right: tip at 144, tail's end at 168. Mutation: let a new
/// mark sit under an earlier arrow.
#[test]
fn a_later_mark_under_an_earlier_arrow_has_no_room() {
    let arrow = json!([{"highlight":{"id":"a","target":{"box":[100,10,40,20]},"style":"arrow"}}]);
    for (mark, path) in [
        (
            json!({"highlight":{"id":"b","target":{"box":[150,10,40,20]},"style":"box"}}),
            "put[0].highlight",
        ),
        (
            json!({"callout":{"id":"b","target":{"box":[150,10,40,20]},"text":"Save"}}),
            "put[0].callout",
        ),
    ] {
        let error = prepared(&[arrow.clone(), json!([mark])]).expect_err("under the arrow");
        let PrepareError::Layout(refusal) = &error else {
            panic!("{error:?}");
        };
        assert_eq!(
            (
                refusal.step.as_ref().map(WireId::as_str),
                refusal.path.as_str(),
                refusal.code
            ),
            (Some("s1"), path, ErrorCode::NoRoom)
        );
    }
    let beside = prepared(&[
        arrow,
        json!([{"highlight":{"id":"b","target":{"box":[200,10,40,20]},"style":"box"}}]),
    ])
    .expect("clear of the arrow");
    assert_eq!(item(&beside, "b").primitives.len(), 2);
}

/// An arrow's white edge lies 1 px, 0.5 canvas units, outside its violet stroke all round. From
/// the right of a thing at x 600..640 its tip is at x 644. The edge's head sides are parallel to
/// the core's and 0.5 out, so the core's tip trails by 0.5·√(4.5² + 2.5²)/2.5 ≈ 1.029 56, its
/// base is 4.5 behind that at 649.529 56, and the edge's base is 0.5 further, reaching
/// 6.029 56·2.5/4.5 ≈ 3.349 76 each side. The bars run from the tail's end at 668 to the core's
/// base, 2 and 1 wide with round ends. Mutation: no lead.
#[test]
fn an_arrow_s_white_edge_lies_a_pixel_outside_its_stroke() {
    let result = prepared(&[json!([
        {"highlight":{"id":"h","target":{"box":[600,350,40,20]},"style":"arrow"}}
    ])])
    .expect("prepared");
    let mark = item(&result, "h");
    let heads: Vec<(u32, Vec<[f32; 2]>)> = mark
        .primitives
        .iter()
        .filter_map(|primitive| match primitive {
            Prim::Fill { points, color } => Some((
                color.rgb.get(),
                points.iter().map(|point| [point.x, point.y]).collect(),
            )),
            _ => None,
        })
        .collect();
    let expected = [
        (
            0x00FF_FFFF,
            vec![
                [644.0, 360.0],
                [650.029_56, 356.650_24],
                [650.029_56, 363.349_76],
            ],
        ),
        (
            MARK_RGB,
            vec![
                [645.029_56, 360.0],
                [649.529_56, 357.5],
                [649.529_56, 362.5],
            ],
        ),
    ];
    assert_eq!(heads.len(), 2);
    for ((rgb, points), (want_rgb, want)) in heads.iter().zip(&expected) {
        assert_eq!(rgb, want_rgb);
        for (got, want) in points.iter().zip(want) {
            assert!(
                (got[0] - want[0]).abs() < 1e-3 && (got[1] - want[1]).abs() < 1e-3,
                "{heads:?}"
            );
        }
    }
    let bars = rects(&mark);
    assert_eq!(bars.len(), 2);
    for ((rect, radius, fill, _), (want, want_radius, rgb)) in bars.iter().zip([
        ([649.529_56, 359.0, 18.470_44, 2.0], 1.0, 0x00FF_FFFF),
        ([649.529_56, 359.5, 18.470_44, 1.0], 0.5, MARK_RGB),
    ]) {
        assert!(near(*rect, want), "{rect:?}");
        assert_eq!(
            (*radius, fill.map(|paint| paint.rgb.get())),
            (want_radius, Some(rgb))
        );
    }
}

/// A spotlight round a wide, short thing keeps corners of 8 px rather than looping. Mutation:
/// loop it.
#[test]
fn a_wide_spotlight_keeps_corners_of_eight() {
    let result = prepared(&[json!([
        {"highlight":{"id":"h","target":{"box":[100,100,400,20]},"style":"spotlight"}}
    ])])
    .expect("prepared");
    let ring = outline(&rects(&item(&result, "h")), 0x00FF_FFFF);
    assert!(
        near(ring.0, [93.828_43, 93.828_43, 412.343_15, 32.343_15]),
        "{:?}",
        ring.0
    );
    assert!((ring.1 - 6.0).abs() < 1e-3, "{}", ring.1);
}

#[test]
fn a_label_with_no_legal_side_is_refused() {
    let error = prepared(&[json!([
        {"callout":{"id":"c","target":{"box":[0,0,1280,720]},"text":"Everything"}}
    ])])
    .expect_err("no room");
    let PrepareError::Layout(refusal) = &error else {
        panic!("{error:?}");
    };
    assert_eq!(
        (
            refusal.step.as_ref().map(WireId::as_str),
            refusal.path.as_str(),
            refusal.code
        ),
        (Some("s0"), "put[0].callout", ErrorCode::NoRoom)
    );
}

#[test]
fn the_canvas_maps_onto_its_own_display_in_logical_pixels_and_nowhere_else() {
    let size = [1280.0, 720.0];
    assert_eq!(
        screen::placement(DISPLAY, size, DISPLAY),
        Some(Affine([2.0, 0.0, 0.0, 2.0, 0.0, 0.0]))
    );
    let scaled = ScreenDisplay {
        dpi: 144,
        ..DISPLAY
    };
    let Some(Affine([x, 0.0, 0.0, y, 0.0, 0.0])) = screen::placement(scaled, size, scaled) else {
        panic!("150% placement");
    };
    assert!((x - 4.0 / 3.0).abs() < 1e-6 && (y - 4.0 / 3.0).abs() < 1e-6);
    let portrait = ScreenDisplay {
        size: [1440, 2560],
        ..DISPLAY
    };
    assert_eq!(
        screen::placement(portrait, [405.0, 720.0], portrait),
        Some(Affine([1440.0 / 405.0, 0.0, 0.0, 2560.0 / 720.0, 0.0, 0.0]))
    );
    assert_eq!(
        screen::placement(DISPLAY, size, scaled),
        None,
        "another scaling"
    );
    let moved = ScreenDisplay {
        origin: [2560, 0],
        ..DISPLAY
    };
    assert_eq!(
        screen::placement(DISPLAY, size, moved),
        None,
        "another display"
    );
    assert_eq!(
        screen::placement(DISPLAY, [320.0, 180.0], DISPLAY),
        None,
        "over the scale cap"
    );
    assert_eq!(
        screen::placement(
            ScreenDisplay { dpi: 0, ..DISPLAY },
            size,
            ScreenDisplay { dpi: 0, ..DISPLAY }
        ),
        None
    );
}

#[test]
fn no_box_or_display_number_reaches_a_debug_output_or_the_stored_step() {
    let marker = "zq-sentinel";
    let diagnostics = |marker, highlight, callout, display| {
        let mut begin = header();
        begin.display = Some(display);
        let authored = step(&json!([
            {"highlight":{"id":"h","target":{"box":highlight}}},
            {"callout":{"id":"c","target":{"box":callout},"text":marker}}
        ]));
        let stored = screen::without_boxes(&authored);
        let mut outputs = vec![
            format!("{authored:?}"),
            format!("{stored:?}"),
            format!("{begin:?}"),
            format!("{:?}", Record::Begin(begin)),
        ];
        outputs.extend(
            authored
                .put
                .iter()
                .chain(stored.put.iter())
                .map(|op| format!("{op:?}")),
        );
        (stored, outputs)
    };
    let (stored, outputs) = diagnostics(
        marker,
        [777.25; 4],
        [777.25, 10.0, 20.0, 20.0],
        ScreenDisplay {
            origin: [77_725, 77_726],
            size: [2560, 1440],
            dpi: 77_727,
        },
    );
    assert!(
        outputs
            == diagnostics(
                "ab-location",
                [888.75; 4],
                [888.75, 30.0, 40.0, 50.0],
                ScreenDisplay {
                    origin: [88_835, 88_836],
                    size: [1920, 1080],
                    dpi: 88_837
                },
            )
            .1,
        "screen label or coordinates affected Debug"
    );
    for output in &outputs {
        for absent in ["777", "77725", "77727", marker] {
            assert!(
                !output.contains(absent),
                "screen Debug contains private fields"
            );
            assert!(
                !output.contains(&format!("{:?}", absent.as_bytes())),
                "screen Debug contains private field bytes"
            );
        }
    }
    let bytes = serde_json::to_string(&stored).expect("stored JSON");
    assert!(!bytes.contains("777"), "a box in the stored step");
    assert!(bytes.contains(marker), "labels are kept");
    for op in stored.put.iter() {
        let target = match op {
            Op::Highlight(mark) => &mark.target,
            Op::Callout(label) => &label.target,
            _ => panic!("only marks"),
        };
        let kumochi_scene::record::Target::Box(bounds) = target else {
            panic!("a box target");
        };
        assert_eq!(
            bounds.map(|value| f32::from(value).to_bits()),
            PLACEHOLDER_BOX.map(f32::to_bits)
        );
    }
}

#[test]
fn a_screen_callout_s_entrance_scales_it_but_the_frame_names_the_placement() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let layout = LayoutState::new(&scene);
    let put = step(&json!([
        {"callout":{"id":"c","text":"hi","target":{"box":[100,100,200,50]},"enter":"grow","dur":400}}
    ]));
    let Admission::New(candidate) = scene.admit(&put, &budget).expect("admitted") else {
        panic!("new step")
    };
    let committed = scene.commit(candidate, &mut budget).expect("committed");
    let input = PrepareInput::new(
        committed.preparation,
        layout.clone(),
        SurfaceGeometry::Overlay {
            default_canvas: [960.0, 600.0],
        },
        Arc::new(Theme::default()),
    )
    .expect("consecutive preparation")
    .with_paint_cap(Some(PaintWork::LIMITS));
    let prepared = prepare(input, &mut Measure, &AtomicBool::new(false)).expect("prepared");
    let segment = synthetic_duration_ms(prepared.step().say.as_ref());
    let mut view = SceneView::new(&layout, 1);
    assert!(view.set_screen(&header(), Some(DISPLAY)));
    view.activate(prepared, 0, segment, &mut Frame::new())
        .expect("activated");
    let mut frame = Frame::new();
    view.frame(0, &mut frame).expect("sampled");
    let [item] = frame.items() else {
        panic!("one callout")
    };
    assert!(
        item.transform.0[0] > 0.0 && item.transform.0[0] < 1.0,
        "a grow enters at a tenth of the placement: {:?}",
        item.transform
    );
    assert_eq!(
        frame.screen_scale(),
        Some(2.0),
        "the stable placement, not the entrance's pose"
    );
    view.frame(u64::MAX, &mut frame).expect("settled");
    assert_eq!(
        frame.items()[0].transform.0,
        [2.0, 0.0, 0.0, 2.0, 0.0, 0.0],
        "settled at the placement"
    );
}

#[test]
fn a_screen_view_sits_on_its_own_display_keeps_off_the_stage_and_paints_nothing_unplaced() {
    let marked = prepared(&[json!([
        {"highlight":{"id":"h","target":{"box":[100,100,200,50]}}}
    ])])
    .expect("prepared");
    let painted = |view: &SceneView| {
        let mut frame = Frame::new();
        view.frame(u64::MAX, &mut frame).expect("sampled");
        frame
            .items()
            .iter()
            .map(|item| item.transform)
            .collect::<Vec<_>>()
    };
    let resting = painted(&SceneView::new(&marked.after, 1));
    assert_eq!(
        resting.len(),
        1,
        "the single authored highlight is visible at rest"
    );
    let twice = Affine([2.0, 0.0, 0.0, 2.0, 0.0, 0.0]);
    let on_screen: Vec<Affine> = resting.iter().map(|at| twice.compose(*at)).collect();
    let stable = |view: &SceneView| {
        let mut frame = Frame::new();
        view.frame(u64::MAX, &mut frame).expect("sampled");
        frame.screen_scale()
    };
    let mut view = SceneView::new(&marked.after, 1);
    let moved = ScreenDisplay {
        origin: [2560, 0],
        ..DISPLAY
    };
    for (header, overlay) in [
        (header(), None),
        (header(), Some(moved)),
        (model_header(), Some(DISPLAY)),
    ] {
        assert!(!view.set_screen(&header, overlay));
        assert_eq!(painted(&view), [], "{overlay:?}");
        assert_eq!(stable(&view), None, "{overlay:?}");
    }
    assert!(view.set_screen(&header(), Some(DISPLAY)));
    assert_eq!(painted(&view), on_screen);
    assert_eq!(stable(&view), Some(2.0), "the placement, before any motion");
    assert!(!view.set_stage(rect([0.0, 0.0, 300.0, 200.0])));
    assert_eq!(painted(&view), on_screen, "the stage never moves it");
    let card = Begin {
        surface: Surface::Overlay,
        ..header()
    };
    let mut ordinary = SceneView::new(&marked.after, 1);
    assert!(!ordinary.set_screen(&card, Some(DISPLAY)));
    assert_eq!(painted(&ordinary), resting);
    assert_eq!(stable(&ordinary), None, "only a screen scene has one");
    assert!(ordinary.set_stage(rect([0.0, 0.0, 300.0, 200.0])));
    let scene = SceneState::begin(header()).expect("scene");
    let mut begun = SceneView::new(&LayoutState::new(&scene), scene.activated());
    for overlay in [Some(DISPLAY), None] {
        assert_eq!(begun.set_screen(&header(), overlay), overlay.is_some());
        assert_eq!(painted(&begun), [], "a begun screen scene with no step");
    }
}

/// The points of a drawn line, its width, colour, and whether it is closed or dashed.
fn leader(item: &Item) -> (Vec<Vec2>, f32, Paint, bool, bool) {
    item.primitives
        .iter()
        .find_map(|primitive| match primitive {
            Prim::Line {
                points,
                closed,
                color,
                width,
                dashed,
            } => Some((points.to_vec(), *width, *color, *closed, *dashed)),
            _ => None,
        })
        .expect("a leader line")
}

/// Whether `point` lies on one of `rect`'s edges, within a thousandth of a unit.
fn on_edge(rect: Rect, point: Vec2) -> bool {
    let inside = point.x >= rect.origin.x - 1e-3
        && point.x <= rect.max().x + 1e-3
        && point.y >= rect.origin.y - 1e-3
        && point.y <= rect.max().y + 1e-3;
    let edge = (point.x - rect.origin.x).abs() < 1e-3
        || (point.x - rect.max().x).abs() < 1e-3
        || (point.y - rect.origin.y).abs() < 1e-3
        || (point.y - rect.max().y).abs() < 1e-3;
    inside && edge
}

#[test]
fn a_callout_leads_from_its_label_to_its_target_s_padded_edge() {
    let result = prepared(&[json!([
        {"callout":{"id":"c","target":{"box":[100,100,40,20]},"text":"Save"}}
    ])])
    .expect("prepared");
    let label = item(&result, "c").bounds;
    let (points, width, color, closed, dashed) = leader(&item(&result, "c"));
    assert_eq!(points.len(), 2, "a straight segment");
    assert!(!closed && !dashed);
    assert_eq!(
        (width, color.rgb.get()),
        (0.5, MARK_RGB),
        "one logical pixel"
    );
    let [from, to] = [points[0], points[1]];
    assert!(on_edge(label, from), "{from:?} starts on the label");
    assert!(
        on_edge(rect([98.0, 98.0, 44.0, 24.0]), to),
        "{to:?} ends on the target's padded edge"
    );
    // The label sits above, so the leader is the vertical gap between them. Its one-logical-pixel
    // stroke is centred on a logical pixel: 120.25 canvas units is 240.5 logical pixels.
    assert!(
        near(
            Rect {
                origin: from,
                size: to - from
            },
            [120.25, 93.0, 0.0, 5.0]
        ),
        "{from:?}..{to:?}"
    );
}

#[test]
fn a_vertical_leader_centres_its_stroke_on_a_logical_pixel() {
    let result = prepared(&[json!([
        {"callout":{"id":"c","target":{"box":[160,160,120,60]},"text":"Screen note","side":"top"}}
    ])])
    .expect("prepared");
    let (points, width, ..) = leader(&item(&result, "c"));
    assert_eq!(width, 0.5, "one logical pixel");
    let [from, to] = [points[0], points[1]];
    assert_eq!(from.x, to.x, "the leader is vertical");
    // The stamped display puts two logical pixels in a canvas unit, so a stroke centred on a
    // logical pixel centre lands on one target pixel centre instead of two half-covered columns.
    assert_eq!(from.x * 2.0, 440.5, "centred on a target pixel");
    assert_eq!(to.x * 2.0, 440.5, "centred on a target pixel");
    assert_eq!(
        (from.y, to.y),
        (153.0, 158.0),
        "the chip's bottom to the target's padded top"
    );
}

#[test]
fn a_leader_may_cross_a_containing_mark_and_the_label_keeps_the_first_fitting_side() {
    let result = prepared(&[
        json!([{"highlight":{"id":"p","target":{"box":[500,250,240,120]},"style":"box"}}]),
        json!([{"callout":{"id":"c","target":{"box":[600,300,20,10]},"text":"Save"}}]),
    ])
    .expect("prepared");
    let label = item(&result, "c").bounds;
    let panel = item(&result, "p").bounds;
    // Top is the first side that fits, above the panel's outline.
    assert!(
        label.max().y <= panel.origin.y + 1e-3,
        "{label:?} {panel:?}"
    );
    let (points, ..) = leader(&item(&result, "c"));
    let [from, to] = [points[0], points[1]];
    // Every side of a containing mark crosses it: the leader is kept, not dropped.
    let crosses = from.y < panel.max().y
        && to.y > panel.origin.y
        && from.x > panel.origin.x
        && from.x < panel.max().x;
    assert!(crosses, "{from:?}..{to:?} crosses {panel:?}");
}

#[test]
fn a_leader_stops_at_the_visible_border_of_its_field_s_mark() {
    let field = [600, 300, 40, 20];
    let result = prepared(&[json!([
        {"highlight":{"id":"h","target":{"box":field},"style":"box"}},
        {"callout":{"id":"c","target":{"box":field},"text":"Save"}}
    ])])
    .expect("prepared");
    let mark = item(&result, "h").bounds;
    let [from, to] = [
        leader(&item(&result, "c")).0[0],
        leader(&item(&result, "c")).0[1],
    ];
    assert!(on_edge(mark, to), "{to:?} stops on {mark:?}");
    // It never enters the mark's stroke or its hole on the way.
    let middle = from + (to - from) * 0.5;
    assert!(
        !(middle.x > mark.origin.x
            && middle.x < mark.max().x
            && middle.y > mark.origin.y
            && middle.y < mark.max().y),
        "{middle:?} is inside {mark:?}"
    );
}

#[test]
fn a_ref_leader_ends_on_the_referenced_mark_without_double_padding() {
    let result = prepared(&[json!([
        {"highlight":{"id":"h","target":{"box":[600,300,40,20]},"style":"box"}},
        {"callout":{"id":"c","target":{"ref":"h"},"text":"Save"}}
    ])])
    .expect("prepared");
    let mark = item(&result, "h").bounds;
    let to = leader(&item(&result, "c")).0[1];
    assert!(on_edge(mark, to), "{to:?} floats off {mark:?}");
}

#[test]
fn a_corner_leader_starts_on_the_chip_s_rounded_border() {
    let result = prepared(&[json!([
        {"callout":{"id":"c","target":{"box":[600,300,40,20]},"text":"Save","side":"top-right"}}
    ])])
    .expect("prepared");
    let label = item(&result, "c");
    let (chip, radius, ..) = rects(&label)[0];
    let from = leader(&label).0[0];
    // The near corner is the chip's bottom-left; its arc is `radius` from the corner's centre.
    let centre = Vec2::new(chip.origin.x + radius, chip.max().y - radius);
    assert!(
        ((from - centre).x.hypot((from - centre).y) - radius).abs() < 1e-3,
        "{from:?} is off the rounded {chip:?} (r {radius})"
    );
}

#[test]
fn a_label_takes_a_clear_side_when_the_first_fitting_one_crosses_a_mark() {
    // A panel around the field puts the first chip's side well above it, where an inner mark
    // lies on the leader's way down; the bottom side is clear.
    let result = prepared(&[json!([
        {"highlight":{"id":"p","target":{"box":[400,200,400,300]},"style":"box"}},
        {"highlight":{"id":"m","target":{"box":[560,310,80,10]},"style":"box"}},
        {"callout":{"id":"c","target":{"box":[580,340,40,20]},"text":"Save"}}
    ])])
    .expect("prepared");
    let (panel, obstacle, label) = (
        item(&result, "p").bounds,
        item(&result, "m").bounds,
        item(&result, "c").bounds,
    );
    assert!(
        label.origin.y >= panel.max().y,
        "{label:?} is below {panel:?}"
    );
    let [from, to] = {
        let points = leader(&item(&result, "c")).0;
        [points[0], points[1]]
    };
    for at in 0..=100u8 {
        let point = from + (to - from) * (f32::from(at) / 100.0);
        let inside = point.x > obstacle.origin.x
            && point.x < obstacle.max().x
            && point.y > obstacle.origin.y
            && point.y < obstacle.max().y;
        assert!(
            !inside,
            "{point:?} of {from:?}..{to:?} crosses {obstacle:?}"
        );
    }
}

#[test]
fn a_leader_over_an_underline_stays_out_of_its_field_s_text() {
    let field = [600, 300, 40, 20];
    let result = prepared(&[json!([
        {"highlight":{"id":"h","target":{"box":field},"style":"underline"}},
        {"callout":{"id":"c","target":{"box":field},"text":"Save"}}
    ])])
    .expect("prepared");
    let points = leader(&item(&result, "c")).0;
    let [from, to] = [points[0], points[1]];
    assert!(to.y <= 300.0 + 1e-3, "{from:?}..{to:?} enters the field");
    assert!(
        on_edge(rect([598.0, 298.0, 44.0, 24.0]), to),
        "{to:?} is off the padded edge"
    );
}

/// Whether the item paints `text`.
fn writes(item: &Item, text: &str) -> bool {
    item.primitives
        .iter()
        .any(|primitive| matches!(primitive, Prim::Text { text: written, .. } if written.as_str() == text))
}

/// Whether the item paints a leader.
fn draws_line(item: &Item) -> bool {
    item.primitives
        .iter()
        .any(|primitive| matches!(primitive, Prim::Line { .. }))
}

/// Samples a leader segment, panicking at the first point inside `field`.
fn stays_off(from: Vec2, to: Vec2, field: Rect) {
    for at in 0..=100u8 {
        let point = from + (to - from) * (f32::from(at) / 100.0);
        assert!(
            !(point.x > field.origin.x
                && point.x < field.max().x
                && point.y > field.origin.y
                && point.y < field.max().y),
            "{point:?} of {from:?}..{to:?} cuts {field:?}"
        );
    }
}

#[test]
fn a_ref_leader_never_cuts_through_its_field() {
    // Only the top chip fits between the picture's edges, and the bar is under the field.
    let field = rect([15.0, 710.0, 1250.0, 5.0]);
    let result = prepared(&[json!([
        {"highlight":{"id":"h","style":"underline","target":{"box":[15,710,1250,5]}}},
        {"callout":{"id":"c","text":"A","side":"top","target":{"ref":"h"}}}
    ])])
    .expect("prepared");
    let points = leader(&item(&result, "c")).0;
    stays_off(points[0], points[1], field);
}

#[test]
fn a_ref_leader_stops_at_a_field_between_blockers() {
    // An underline between two marks, so only top or bottom can fit.
    let field = rect([600.0, 706.0, 40.0, 6.0]);
    let result = prepared(&[json!([
        {"highlight":{"id":"l","target":{"box":[540,690,50,25]},"style":"box"}},
        {"highlight":{"id":"r","target":{"box":[645,690,50,25]},"style":"box"}},
        {"highlight":{"id":"h","target":{"box":[600,706,40,6]},"style":"underline"}},
        {"callout":{"id":"c","target":{"ref":"h"},"text":"Save"}}
    ])])
    .expect("prepared");
    let label = item(&result, "c");
    assert_eq!(
        label.bounds,
        rect([600.0, 691.0, 40.0, 15.0]),
        "a fitting label stays"
    );
    assert!(writes(&label, "Save"), "the label paints its text");
    assert!(
        label.bounds.max().y <= field.origin.y + 1e-3,
        "{:?} is not flush above {field:?}",
        label.bounds
    );
    assert!(!draws_line(&label), "a flush label draws no leader");
}

#[test]
fn a_rounded_ref_leader_stops_at_its_field() {
    // The panel leaves only the requested top-right chip, whose sharp segment misses the
    // field but whose painted one cuts it.
    let field = rect([605.0, 668.0, 70.0, 18.0]);
    let result = prepared(&[json!([
        {"highlight":{"id":"p","style":"box","target":{"box":[600,60,80,635]}}},
        {"highlight":{"id":"h","style":"underline","target":{"box":[605,668,70,18]}}},
        {"callout":{"id":"c","text":"A","side":"top-right","target":{"ref":"h"}}}
    ])])
    .expect("prepared");
    let points = leader(&item(&result, "c")).0;
    stays_off(points[0], points[1], field);
    assert!(
        (points[1] - Vec2::new(675.0, 668.0)).x.abs() < 1e-3
            && (points[1] - Vec2::new(675.0, 668.0)).y.abs() < 1e-3,
        "{:?} does not stop at the near edge",
        points[1]
    );
}

#[test]
fn a_flush_label_gives_way_to_an_open_side() {
    // A narrow row: the top chip lands on the field and would draw no leader at all, while the
    // bottom side reaches the underline cleanly, so the bottom is preferred.
    let field = rect([600.0, 308.0, 40.0, 6.0]);
    let result = prepared(&[json!([
        {"highlight":{"id":"h","style":"underline","target":{"box":[600,308,40,6]}}},
        {"callout":{"id":"c","text":"A","target":{"ref":"h"}}}
    ])])
    .expect("prepared");
    let label = item(&result, "c");
    assert!(
        label.bounds.origin.y >= field.max().y,
        "{:?} is not below {field:?}",
        label.bounds
    );
    let points = leader(&label).0;
    stays_off(points[0], points[1], field);
}

#[test]
fn a_ref_leader_to_an_arrow_stays_out_of_its_field() {
    // A huge marker wash leaves only the top side.
    let field = rect([600.0, 100.0, 80.0, 3.0]);
    let result = prepared(&[json!([
        {"highlight":{"id":"h","style":"arrow","target":{"box":[600,100,80,3]}}},
        {"highlight":{"id":"m","style":"marker","pad":35,"target":{"box":[40,140,1200,540]}}},
        {"callout":{"id":"c","text":"A","target":{"ref":"h"}}}
    ])])
    .expect("prepared");
    let label = item(&result, "c");
    assert!(writes(&label, "A"), "the label paints its text");
    assert!(
        label.bounds.max().y <= field.origin.y + 1e-3,
        "{:?} is not flush above {field:?}",
        label.bounds
    );
    assert!(!draws_line(&label), "a flush label draws no leader");
}

#[test]
fn a_right_leader_on_a_ring_meets_its_painted_border() {
    // A nearly circular ring: its inner core collapses on both axes.
    let field = [15, 15, 33, 33];
    for target in [json!({"box":field}), json!({"ref":"h"})] {
        let result = prepared(&[json!([
            {"highlight":{"id":"h","target":{"box":field},"style":"ring"}},
            {"callout":{"id":"c","target":target,"text":"A","side":"right"}}
        ])])
        .expect("prepared");
        let (outer, radius, ..) = outline(&rects(&item(&result, "h")), 0x00FF_FFFF);
        let to = leader(&item(&result, "c")).0[1];
        let delta = to - outer.center();
        assert!(
            (delta.x.hypot(delta.y) - radius).abs() < 1e-3,
            "{to:?} is off {outer:?} (r {radius})"
        );
    }
}

#[test]
fn a_corner_leader_ends_on_a_spotlight_s_rounded_border() {
    let field = [100, 100, 20, 20];
    for target in [json!({"box":field}), json!({"ref":"h"})] {
        let result = prepared(&[json!([
            {"highlight":{"id":"h","target":{"box":field},"style":"spotlight"}},
            {"callout":{"id":"c","target":target,"text":"A","side":"top-right"}}
        ])])
        .expect("prepared");
        let (outer, radius, ..) = outline(&rects(&item(&result, "h")), 0x00FF_FFFF);
        let to = leader(&item(&result, "c")).0[1];
        let centre = Vec2::new(outer.max().x - radius, outer.origin.y + radius);
        let delta = to - centre;
        assert!(
            (delta.x.hypot(delta.y) - radius).abs() < 1e-3,
            "{to:?} is off {outer:?} (r {radius})"
        );
    }
}

#[test]
fn a_corner_leader_ends_on_the_mark_s_rounded_border() {
    let field = [600, 300, 40, 20];
    for (name, style, target) in [
        ("box", "box", json!({"box":field})),
        ("ring", "ring", json!({"box":field})),
        ("ref", "box", json!({"ref":"h"})),
    ] {
        let result = prepared(&[json!([
            {"highlight":{"id":"h","target":{"box":field},"style":style}},
            {"callout":{"id":"c","target":target,"text":"Save","side":"top-right"}}
        ])])
        .expect("prepared");
        let (outer, radius, ..) = outline(&rects(&item(&result, "h")), 0x00FF_FFFF);
        let to = leader(&item(&result, "c")).0[1];
        // The leader ends on the corner's arc, not on the sharp corner of the bounds.
        let centre = Vec2::new(outer.max().x - radius, outer.origin.y + radius);
        let delta = to - centre;
        assert!(
            (delta.x.hypot(delta.y) - radius).abs() < 1e-3,
            "{name}: {to:?} is off {outer:?} (r {radius})"
        );
        assert!(
            delta.x >= -1e-3 && delta.y <= 1e-3,
            "{name}: {to:?} inward of the corner"
        );
    }
}

#[test]
fn a_mark_shortens_its_padding_rather_than_cross_another_mark() {
    // Two 60x18 cells six canvas units apart: the default outline would reach into the other.
    let result = prepared(&[json!([
        {"highlight":{"id":"a","target":{"box":[100,100,60,18]},"style":"box"}},
        {"highlight":{"id":"b","target":{"box":[166,100,60,18]},"style":"box"}}
    ])])
    .expect("prepared");
    let (a, b) = (item(&result, "a").bounds, item(&result, "b").bounds);
    assert!(!a.intersects(b), "{a:?} meets {b:?}");
}

#[test]
fn adjacent_fields_have_a_full_physical_row_of_leader_ink() {
    let fields = json!([
        {"highlight":{"id":"a","target":{"box":[456,300,120,18]},"style":"box"}},
        {"callout":{"id":"top","target":{"ref":"a"},"text":"A","side":"right"}},
        {"highlight":{"id":"b","target":{"box":[456,324,120,18]},"style":"box"}},
        {"callout":{"id":"bottom","target":{"ref":"b"},"text":"B","side":"right"}}
    ]);
    for (dpi, scale) in [(96, 1.0), (144, 1.5), (120, 1.25)] {
        let display = ScreenDisplay { dpi, ..DISPLAY };
        let mut begin = model_header();
        screen::stamp(&mut begin, PICTURE, display).expect("stamped");
        let result = prepared_on(begin.clone(), std::slice::from_ref(&fields)).expect("prepared");
        let mut view = SceneView::new(&result.after, 1);
        assert!(view.set_screen(&begin, Some(display)));
        let mut frame = Frame::new();
        view.frame(u64::MAX, &mut frame).expect("settled");
        for (name, mark, y) in [("bottom", "b", 324.0), ("top", "a", 300.0)] {
            let chip = item(&result, name);
            let (points, width, ..) = leader(&chip);
            let rim = outline(&rects(&item(&result, mark)), screen::MARK_EDGE_RGB);
            let field = rect([456.0, y, 120.0, 18.0]);
            assert!(clears(field, rim) && on_edge(rim.0, points[1]));
            assert!(on_edge(chip.bounds, points[0]));
            assert_eq!(points[0].x, chip.bounds.origin.x);
            assert_eq!(points[1].x, rim.0.max().x);
            stays_off(points[0], points[1], field);
            assert_eq!(points[0].y, points[1].y);
            let shown = frame
                .items()
                .iter()
                .find(|i| i.handle == chip.handle)
                .expect("shown");
            let pose = Affine::pose(scale, 0.0, Vec2::default()).compose(shown.transform);
            let center = pose.point(points[1]).y;
            assert_eq!(width * pose.0[3], scale, "one logical pixel");
            assert!((center - 2.0 * field.center().y).abs() <= scale * 0.5);
            match dpi {
                96 => assert_eq!(center, 2.0 * field.center().y + 0.5),
                144 => assert_eq!(center, 2.0 * field.center().y + 0.75),
                120 if name == "bottom" => assert_eq!(center, 665.625),
                _ => {}
            }
            let half = scale * 0.5;
            let (low, high) = (center - half, center + half);
            assert!(
                low.ceil() + 1.0 <= high,
                "{name} at {dpi}: y=[{low},{high}]"
            );
        }
    }
}

#[test]
fn a_leader_uses_the_other_row_when_its_stroke_would_enter_a_field() {
    let mut begin = model_header();
    screen::stamp(
        &mut begin,
        PICTURE,
        ScreenDisplay {
            dpi: 120,
            ..DISPLAY
        },
    )
    .expect("stamped");
    let result = prepared_on(
        begin,
        &[json!([
            {"callout":{"id":"c","target":{"box":[456,300,120,18]},"text":"A","side":"right"}},
            {"highlight":{"id":"bar","target":{"box":[580,309.4375,2,2]},"style":"underline"}}
        ])],
    )
    .expect("prepared");
    let (points, width, ..) = leader(&item(&result, "c"));
    assert_eq!((points[0].x, points[1].x), (584.75, 578.5));
    assert_eq!(points[0].y, points[1].y);
    assert_eq!(width, 0.625);
    let y = points[0].y * 2.0;
    assert!(y + width <= 618.875, "ink enters the neighbour");
    assert!((y - width).ceil() + 1.0 <= y + width, "no full row at {y}");
    assert!((y - 618.0).abs() <= width);
}

#[test]
fn a_later_chip_and_a_leader_keep_clear_in_either_order_across_steps() {
    let mut begin = model_header();
    screen::stamp(
        &mut begin,
        PICTURE,
        ScreenDisplay {
            dpi: 120,
            ..DISPLAY
        },
    )
    .expect("stamped");
    let a =
        json!({"callout":{"id":"a","target":{"box":[456,308.5,120,1]},"text":"A","side":"right"}});
    let b = json!({"callout":{"id":"b","target":{"box":[574,334.5,2,2]},"text":"B","side":"top"}});
    let far =
        json!([{"highlight":{"id":"u","style":"underline","target":{"box":[100,100,10,10]}}}]);
    for put in [json!([a, b]), json!([b, a])] {
        let first = prepared_on(begin.clone(), std::slice::from_ref(&put)).expect("prepared");
        let next = prepared_on(begin.clone(), &[put, far.clone()]).expect("updated");
        let (p, width, ..) = leader(&item(&first, "a"));
        assert_eq!((p[0].x, p[1].x), (584.75, 578.5));
        assert_eq!(p[0].y, p[1].y);
        let ink = rect([578.5, p[1].y - width * 0.5, 6.25, width]);
        let chip = item(&first, "b").bounds;
        assert!(!chip.intersects(ink), "{chip:?} overlaps {ink:?}");
        assert!((p[0].y * 2.0 - width).ceil() + 1.0 <= p[0].y * 2.0 + width);
        for name in ["a", "b"] {
            let before = item(&first, name);
            let after = item(&next, name);
            assert_eq!(before.bounds, after.bounds);
            assert_eq!(leader(&before).0, leader(&after).0);
        }
    }
}

#[test]
fn a_cached_side_keeps_its_clear_leader_not_the_blocked_logical_line() {
    let mut begin = model_header();
    let display = ScreenDisplay {
        size: [1366, 768],
        dpi: 120,
        ..DISPLAY
    };
    screen::stamp(&mut begin, [1280, 719], display).expect("stamped");
    let put = json!([
        {"callout":{"id":"a","text":"A","side":"right","target":{"box":[456,95.75,120,0.75]}}},
        {"callout":{"id":"b","text":"B","side":"top","target":{"box":[574,134.6875,2,2]}}},
        {"highlight":{"id":"d","style":"underline","target":{"box":[589,93.390_625,3,2]}}}
    ]);
    let first = prepared_on(begin.clone(), std::slice::from_ref(&put)).expect("prepared");
    let a = item(&first, "a");
    let b = item(&first, "b");
    let (p, width, ..) = leader(&a);
    assert_eq!(p[0].x, a.bounds.origin.x);
    assert!(p[0].x > p[1].x && p[1].x > 576.0);
    assert_eq!(p[0].y, p[1].y);
    assert!(p[1].y > 95.75 && p[1].y < 96.5);
    let (low, high) = (p[0].y - width * 0.5, p[0].y + width * 0.5);
    assert!(low >= 95.390_625 && high <= b.bounds.origin.y);
    assert!(b.bounds.max().y < 134.6875 && b.bounds.max().x > p[1].x);
    let axis = screen::placement(display, [1280.0, 719.0], display)
        .expect("matched")
        .0[3]
        * 1.25;
    assert!(low * axis <= 102.0 && high * axis >= 103.0);

    let far =
        json!([{"highlight":{"id":"u","style":"underline","target":{"box":[100,100,10,10]}}}]);
    let next = prepared_on(begin.clone(), &[put.clone(), far]).expect("updated");
    for (name, before) in [("a", &a), ("b", &b)] {
        let after = item(&next, name);
        assert_eq!(after.handle, before.handle);
        assert_eq!(
            after.bounds, before.bounds,
            "{p:?} stays clear of {:?}",
            b.bounds
        );
        assert_eq!(leader(&after).0, leader(before).0);
    }

    for obstacle in [[589.0, 95.5, 3.0, 1.125], [577.0, 95.875, 2.0, 0.1875]] {
        let near = json!([{"highlight":{"id":"u","style":"underline","target":{"box":obstacle}}}]);
        let blocked = prepared_on(begin.clone(), &[put.clone(), near]).expect("obstructed");
        assert!(
            item(&blocked, "a").bounds.max().y < 95.75,
            "must give up the right side for {obstacle:?}"
        );
    }
}

#[test]
fn a_leader_fills_a_row_even_when_its_centre_is_blocked() {
    let mut begin = model_header();
    screen::stamp(
        &mut begin,
        PICTURE,
        ScreenDisplay {
            dpi: 120,
            ..DISPLAY
        },
    )
    .expect("stamped");
    for top in [300.15625, 300.1875] {
        let result = prepared_on(
            begin.clone(),
            &[json!([
                {"callout":{"id":"a","target":{"box":[456,top,120,18]},"text":"A","side":"right"}},
                {"highlight":{"id":"bar","target":{"box":[580,309.53125,2,2]},"style":"underline"}}
            ])],
        )
        .expect("prepared");
        let (p, width, ..) = leader(&item(&result, "a"));
        assert_eq!((p[0].x, p[1].x), (584.75, 578.5));
        assert_eq!(p[0].y, p[1].y);
        let y = p[1].y * 2.0;
        assert!(y + width <= 619.0625, "ink enters the neighbour at {y}");
        assert!(y - width <= 618.0 && y + width >= 619.0, "split row at {y}");
    }
}

#[test]
fn a_bare_leader_aims_inside_the_field_not_just_its_padding() {
    let panel =
        json!({"highlight":{"id":"p","style":"box","target":{"box":[78.4375,224,200,200]}}});
    let neighbour = json!({"highlight":{"id":"b","style":"underline","target":{"box":[178.578_125,321.375,30,18]}}});
    let label =
        json!({"callout":{"id":"a","text":"A","side":"top","target":{"box":[148.5625,324,30,18]}}});
    for put in [json!([panel, neighbour, label]), json!([panel, label])] {
        let points = portrait_leader(put);
        assert!(
            points[1].x > 148.5625 && points[1].x < 178.5625,
            "{points:?} misses A"
        );
    }
}

#[test]
fn a_bare_leader_does_not_point_at_a_field_in_the_gap() {
    let points = portrait_leader(json!([
        {"callout":{"id":"a","text":"A","side":"top","target":{"box":[118.4375,324,120,18]}}},
        {"callout":{"id":"b","text":"B","side":"right","target":{"box":[178.578_125,321.375,90,2.5]}}}
    ]));
    assert!(
        points[1].x > 118.4375 && points[1].x < 178.578_13,
        "{points:?} must reach A before B"
    );
}

fn portrait_leader(put: Value) -> Vec<Vec2> {
    let mut begin = model_header();
    let display = ScreenDisplay {
        size: [768, 1366],
        dpi: 120,
        ..DISPLAY
    };
    screen::stamp(&mut begin, [404, 720], display).expect("stamped");
    let result = prepared_on(begin.clone(), std::slice::from_ref(&put)).expect("prepared");
    let points = leader(&item(&result, "a")).0;
    assert_eq!(points[0].x, points[1].x, "vertical leader");
    assert!(
        points[0].y < points[1].y && (points[1].y - 321.364_56).abs() < 0.001,
        "the butt stays on the top of A's padding"
    );
    let unrelated =
        json!([{"highlight":{"id":"u","style":"underline","target":{"box":[10,10,20,10]}}}]);
    let updated = prepared_on(begin, &[put, unrelated]).expect("updated");
    assert_eq!(leader(&item(&updated, "a")).0, points, "unrelated update");
    points
}

#[test]
fn a_leader_covers_a_whole_pixel_on_each_independently_scaled_axis() {
    for (dpi, size, picture, target, side) in [
        (
            120_u16,
            [1366, 768],
            [1280, 719],
            [456, 324, 120, 18],
            "right",
        ),
        (120, [768, 1366], [404, 720], [118, 324, 120, 18], "top"),
        (192, [3456, 2234], [1113, 720], [456, 300, 120, 18], "right"),
    ] {
        let display = ScreenDisplay {
            size,
            dpi: u32::from(dpi),
            ..DISPLAY
        };
        let mut begin = model_header();
        screen::stamp(&mut begin, picture, display).expect("stamped");
        let result = prepared_on(
            begin,
            &[json!([
                {"callout":{"id":"c","target":{"box":target},"text":"A","side":side}}
            ])],
        )
        .expect("prepared");
        let (p, width, ..) = leader(&item(&result, "c"));
        let [x, y] = picture.map(|v| f32::from(u16::try_from(v).expect("picture")));
        let pose = screen::placement(display, [x, y], display).expect("matched display");
        let (at, axis) = if side == "right" {
            assert_eq!(p[0].y, p[1].y);
            (p[0].y, pose.0[3])
        } else {
            assert_eq!(p[0].x, p[1].x);
            (p[0].x, pose.0[0])
        };
        let scale = axis * (f32::from(dpi) / 96.0);
        if dpi == 192 {
            assert!((at * scale - 959.0).abs() < 0.001, "keep the 2× run");
        }
        let low = (at - width * 0.5) * scale;
        let high = (at + width * 0.5) * scale;
        assert!(low.ceil() + 1.0 <= high, "{side}: [{low}, {high}]");
    }
}

#[test]
fn adjacent_fields_leave_page_between_their_white_edges_at_each_display_scale() {
    use kumochi_scene::{
        display::{rect_corners, rounded_outline},
        limits::MAX_SCREEN_SCALE,
    };

    let fields = json!([
        {"highlight":{"id":"a","target":{"box":[456,300,120,18]},"style":"box"}},
        {"highlight":{"id":"b","target":{"box":[456,324,120,18]},"style":"box"}}
    ]);
    let page = rect([456.0, 320.5, 120.0, 1.0]);
    for (dpi, stroke, width) in [(96, 2.0, 4.0), (120, 2.5, 5.0), (144, 3.0, 5.0)] {
        let mut begin = model_header();
        screen::stamp(&mut begin, PICTURE, ScreenDisplay { dpi, ..DISPLAY }).expect("stamped");
        let result = prepared_on(begin, std::slice::from_ref(&fields)).expect("prepared");
        for (name, y) in [("a", 300.0), ("b", 324.0)] {
            let drawn = rects(&item(&result, name));
            let rim = outline(&drawn, screen::MARK_EDGE_RGB);
            let ink = outline(&drawn, MARK_RGB);
            let field = rect([456.0, y, 120.0, 18.0]);
            assert!(clears(field, rim) && clears(field, ink), "{name} at {dpi}");
            assert_eq!(ink.3.expect("stroke").1 * 2.0, stroke);
            let band = rim.3.expect("edge").1;
            assert_eq!(band * 2.0, width);
            assert!(inside(ink.0, rim.0));
            assert!(!rim.0.intersects(page), "{name} at {dpi}: {:?}", rim.0);
            let hole = Rect::centered(rim.0.center(), rim.0.size - Vec2::new(band, band) * 2.0);
            let (radius, pieces) = rect_corners(rim.0, rim.1, MAX_SCREEN_SCALE);
            assert!(
                rounded_outline(hole, radius - band, u32::try_from(pieces).expect("pieces"))
                    .any(|[x, y]| x + y <= field.origin.x + field.origin.y),
                "{name} at {dpi}: the flattened rim clips the top-left corner"
            );
        }
    }
}

#[test]
fn a_tiny_pad_keeps_the_flattened_corner_off_the_field() {
    use kumochi_scene::{
        display::{rect_corners, rounded_outline},
        limits::MAX_SCREEN_SCALE,
    };

    let display = ScreenDisplay {
        size: [2560, 1600],
        ..DISPLAY
    };
    let mut begin = model_header();
    screen::stamp(&mut begin, [1152, 720], display).expect("stamped");
    let fields = json!([
        {"highlight":{"id":"a","target":{"box":[465,329,120,18]},"style":"box","pad":0.01}},
        {"highlight":{"id":"b","target":{"box":[465,356,120,18]},"style":"box","pad":0.01}}
    ]);
    let result = prepared_on(begin, &[fields]).expect("prepared");
    let (outer, radius, _, border) = outline(&rects(&item(&result, "a")), screen::MARK_EDGE_RGB);
    let band = border.expect("edge").1;
    let hole = Rect {
        origin: outer.origin + Vec2::new(band, band),
        size: outer.size - Vec2::new(band, band) * 2.0,
    };
    let (radius, pieces) = rect_corners(outer, radius, MAX_SCREEN_SCALE);
    assert!(
        rounded_outline(hole, radius - band, u32::try_from(pieces).expect("pieces"))
            .any(|[x, y]| x + y <= 465.0 + 329.0),
        "the flattened white rim clips the field's top-left corner"
    );
}

/// Nine 60x18 cells on a 64x22 pitch: four canvas units between neighbours on every side.
fn dense_cells() -> Vec<[f32; 4]> {
    (-1..=1)
        .flat_map(|row: i16| {
            (-1..=1).map(move |col: i16| {
                [
                    664.0 + f32::from(col) * 64.0,
                    340.0 + f32::from(row) * 22.0,
                    60.0,
                    18.0,
                ]
            })
        })
        .collect()
}

/// One 60x18 box mark, beside another `gap` canvas units to its right.
fn pair(gap: f32) -> Item {
    let result = prepared(&[json!([
        {"highlight":{"id":"a","target":{"box":[100,100,60,18]},"style":"box"}},
        {"highlight":{"id":"b","target":{"box":[160.0 + gap,100,60,18]},"style":"box"}}
    ])])
    .expect("prepared");
    item(&result, "a")
}

#[test]
fn a_shrinking_gap_shrinks_the_corner_before_it_squares_it() {
    // Sweep the gap where the corner's growth runs out: the corner gives way smoothly and
    // never snaps square as the padding jumps back.
    let mut gap = 7.0;
    let mut last = outline(&rects(&pair(gap)), 0x00FF_FFFF).1;
    while gap > 4.5 {
        gap -= 0.05;
        let white = outline(&rects(&pair(gap)), 0x00FF_FFFF).1;
        assert!(
            white <= last + 1e-3,
            "the corner grows as the {gap} gap shrinks"
        );
        assert!(
            last - white < 0.15,
            "the corner jumps at the {gap} gap: {last} to {white}"
        );
        last = white;
    }
    assert!(last > 2.5, "a corner is left at the floor: {last}");
}

#[test]
fn diagonal_marks_at_four_units_keep_their_painted_outlines_apart() {
    // Two cells of the 4-unit grid touching only at a corner: the gap on each axis is 4.
    let result = prepared(&[json!([
        {"highlight":{"id":"a","target":{"box":[600,318,60,18]},"style":"box"}},
        {"highlight":{"id":"b","target":{"box":[664,340,60,18]},"style":"box"}}
    ])])
    .expect("prepared");
    let (a, b) = (item(&result, "a"), item(&result, "b"));
    assert!(
        !a.bounds.intersects(b.bounds),
        "{:?} meets {:?}",
        a.bounds,
        b.bounds
    );
    for (mark, target) in [
        (a, [600.0, 318.0, 60.0, 18.0]),
        (b, [664.0, 340.0, 60.0, 18.0]),
    ] {
        let drawn = rects(&mark);
        assert!(clears(rect(target), outline(&drawn, 0x00FF_FFFF)));
        assert!(clears(rect(target), outline(&drawn, MARK_RGB)));
    }
}

#[test]
fn a_mark_added_later_shrinks_an_earlier_mark_as_one_step_would() {
    let a = json!([{"highlight":{"id":"a","target":{"box":[600,318,60,18]},"style":"box"}}]);
    let b = json!([{"highlight":{"id":"b","target":{"box":[664,340,60,18]},"style":"box"}}]);
    let incremental = prepared(&[a, b]).expect("prepared");
    let together = prepared(&[json!([
        {"highlight":{"id":"a","target":{"box":[600,318,60,18]},"style":"box"}},
        {"highlight":{"id":"b","target":{"box":[664,340,60,18]},"style":"box"}}
    ])])
    .expect("prepared");
    for name in ["a", "b"] {
        assert_eq!(
            item(&incremental, name).bounds,
            item(&together, name).bounds,
            "{name} does not see the other mark"
        );
    }
}

#[test]
fn crowded_marks_keep_their_painted_strokes_apart_without_thinning() {
    let cells = dense_cells();
    let put: Vec<Value> = cells
        .iter()
        .enumerate()
        .map(|(at, cell)| json!({"highlight":{"id":format!("h{at}"),"target":{"box":cell},"style":"box"}}))
        .collect();
    let result = prepared(&[json!(put)]).expect("prepared");
    // Each mark's whole painted outline, the outer white edge, and its two tones.
    let marks: Vec<(Rect, Drawn, Drawn)> = (0..cells.len())
        .map(|at| {
            let drawn = rects(&item(&result, &format!("h{at}")));
            (
                drawn
                    .iter()
                    .map(|(rect, ..)| *rect)
                    .reduce(Rect::union)
                    .expect("a painted outline"),
                outline(&drawn, 0x00FF_FFFF),
                outline(&drawn, MARK_RGB),
            )
        })
        .collect();
    for (at, (_, white, purple)) in marks.iter().enumerate() {
        let target = rect(cells[at]);
        assert!(clears(target, *white), "mark {at}'s edge covers it");
        assert!(clears(target, *purple), "mark {at}'s stroke covers it");
    }
    for a in 0..marks.len() {
        for b in a + 1..marks.len() {
            assert!(
                !marks[a].0.intersects(marks[b].0),
                "marks {a} and {b} paint over each other: {:?} {:?}",
                marks[a].0,
                marks[b].0
            );
        }
    }
    // Crowding changes the corners only: both tones keep their designed widths.
    assert_eq!(marks[4].1.3.expect("edge").1, 2.0);
    assert_eq!(marks[4].2.3.expect("stroke").1, 1.0);
}

#[test]
fn a_matching_pair_takes_one_short_identifier_on_both_sides() {
    // Two documents side by side, each holding its copy of the same fact.
    let left = [120.0, 300.0, 140.0, 18.0];
    let right = [820.0, 300.0, 140.0, 18.0];
    let result = prepared(&[json!([
        {"callout":{"id":"left-label","target":{"box":left},"text":"A","side":"top"}},
        {"callout":{"id":"right-label","target":{"box":right},"text":"A","side":"top"}}
    ])])
    .expect("both labels are admitted, with the same text");
    for (id, own, other) in [("left-label", left, right), ("right-label", right, left)] {
        let label = item(&result, id);
        assert!(
            label
                .primitives
                .iter()
                .any(|prim| matches!(prim, Prim::Text { text, .. } if text.as_str() == "A")),
            "{id} writes the shared identifier"
        );
        assert!(!label.bounds.intersects(rect(own)));
        let (points, ..) = leader(&label);
        let to = points[1];
        // The leader ends on this document's field, not the other one's.
        let near = |area: [f32; 4]| {
            let area = rect(area);
            to.x >= area.origin.x - 2.0
                && to.x <= area.max().x + 2.0
                && to.y >= area.origin.y - 2.0
                && to.y <= area.max().y + 2.0
        };
        assert!(near(own), "{id} leads to its own field: {to:?}");
        assert!(
            !near(other),
            "{id} does not lead to the other field: {to:?}"
        );
    }
    assert_ne!(
        item(&result, "left-label").bounds,
        item(&result, "right-label").bounds
    );
}

#[test]
fn a_screen_step_keeps_its_animation_so_it_is_refused() {
    let step = record(&json!({"step":{"id":"s","put":[
        {"highlight":{"id":"a","target":{"box":[10,10,90,40]}}},
        {"anim":{"target":"ghost","track":"x","keys":[[0,0],[9,9]]}}
    ]}}));
    let Ok(Record::Step(step)) = step else {
        panic!("a screen step")
    };
    let mut alone = step.clone();
    alone.put = Bounded::new(step.put.iter().take(1).cloned().collect()).expect("one mark");
    let scene = SceneState::begin(header()).expect("scene");
    let global = GlobalBudget::default();
    scene.admit(&alone, &global).expect("the mark alone draws");
    assert_eq!(scene.without_lone_anims(&step), None);
    assert_eq!(
        scene
            .admit(&step, &global)
            .expect_err("no tracks here")
            .code,
        ErrorCode::Unsupported
    );
}
