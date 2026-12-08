# Buttons

Every button in both shells is Buttons v2. That means five kinds and two sizes, with the same states
and the same motion. The look and the timing are defined once, in `kumochi_shell_core::button`
(`crates/shell-core/src/button.rs`). Each shell's button draws those tokens with its own framework:
- NativeShell: `ui::button` in `crates/shell-nsh`.
- GPUI: `kumochi_shell::button::Button` in `crates/shell`.

Neither shell has a second button component. Views never pick a colour, a radius or a timing for a
button. They pick a kind, and a size where the place is dense.

## Kinds and sizes

| Kind | For |
|---|---|
| `Primary` | The one commitment in a decision area: Continue, Send, Save shortcut. At most one per area. Settings rows have none, since they save themselves. |
| `Secondary` | Ordinary actions, every Cancel, and every opener that isn't destructive. |
| `Quiet` | Lower emphasis with a visible boundary: GPUI's header controls (Close settings, Close tasks, Back to Kumo), Refresh, and Try again on a chat recovery notice, which sends. Never destructive. |
| `Destructive` | Anything that deletes or can't be undone, openers included: Delete…, Delete everything, Quit while Kumo works, and every confirm that deletes. |
| `Link` | Text alone, for a low-commitment action inside content or beside the status it answers: Try again in a chat row, Older messages, Back and Finish later in onboarding, Not now, Rename, Check connection, Copy code, Dismiss. |

Three rules decide the harder cases:
- **Link or button.** A button is a commitment of its area: its main action, the choices that
  change something, every action in a dialog or confirm (Cancel included), an opener that leads to
  a confirm, and the panel's own controls. A link never deletes, never sends, is never the only way
  forward and never sits in a dialog. It keeps the button role and the arrow cursor. An action
  that opens a web address, such as Manage usage, is GPUI Kit's `Link` and takes the link role.
- **One red per area, and a list is one area.** An opener repeated down a list is secondary, and its
  confirm carries the red: Disconnect… on each connection, Remove… on each voice model. When two
  destructive openers share an area, the lesser one is secondary: Clear… beside Delete…. A single
  opener, like Delete… on an open task, stays destructive.
- **Confirm dialogs.** Cancel is secondary and takes focus when the dialog opens.

| Size | Height | Padding | Radius | For |
|---|---|---|---|---|
| `Default` | 36 | 16 | 9 | Onboarding, dialogs, Settings rows, the erase window |
| `Compact` | 28 | 12 | 8 | The panel header, the peek, task and chat rows, the message box |

Both sizes use a 14-point label at weight 600; a disabled label is weight 500. A link keeps the
size's height and radius with 4 points beside its label.

## States

Each kind has three active faces: rest, hover and pressed. Each face is a fill, a one-point edge, a
label colour, a top light (white fading out by 55% of the height), an inset layer and an outer
shadow. Day and Dusk each have a full set.
- **Rest.** A fill or an edge of at least 3:1 against both the window and the panel surface, with
  soft depth.
- **Hover.** A step you can see in a still. The fill moves, the top light brightens, and the shadow
  lifts in Day or glows in Dusk.
- **Pressed.** The fill goes one step deeper, the light goes out, and the depth turns inward.
- **Disabled.** No fill and no depth: a dashed edge and a lighter label. It ignores hover and press.
- **A link** is its label alone, in the accent colour. Hover deepens it and underlines it, and a
  press deepens it again. It doesn't sink, and disabled it has no edge.
- **Focus.** A two-point ring two points outside the button. The gap shows the surface under it.
  The ring shows only for keyboard focus, and it shows at once.
- **Loading** (GPUI). The button keeps its look and width, a spinner replaces the label, and it
  takes no click, key or accessibility activation.

`crates/shell-core/src/button_tests.rs` checks the contrast rules on both surfaces in both looks:
- every active label reads at 4.5:1 or better;
- every kind at rest but a link has a fill or an edge of 3:1 or more;
- a link's three faces are its label alone, at the contrast the reference board states;
- the disabled face and the ring stay at 3:1 or more.

A token change that breaks one of these fails the build.

## Motion

```mermaid
stateDiagram-v2
    Rest --> Hover: pointer in, 120 ms ease-out
    Hover --> Rest: pointer out, 200 ms ease-out
    Hover --> Pressed: press, 100 ms ease-out, sinks to 97%
    Pressed --> Hover: release, spring back
    Rest --> Disabled: 160 ms
    Disabled --> Rest: 160 ms
```

- The ease-out is `cubic-bezier(0.23, 1, 0.32, 1)`.
- The release springs back. NativeShell uses a spring with stiffness 500 and damping 30. GPUI has
  no spring, so it uses 220 ms on `cubic-bezier(0.34, 1.36, 0.64, 1)`, which overshoots about 4%.
- A change that interrupts another starts from what is on screen.
- Enter and Space activate with no motion.
- A link never scales; only its colours and underline change.
- With Reduce motion on, nothing scales: a press changes the face at once, and a release takes
  160 ms.

Nothing runs at rest. Each shell runs a transition only while a change is under way:
- **NativeShell.** The platform runs native transitions. The button is a group: its face is a layer
  under the label that takes the group's hover and press, and the button itself carries the
  scale. That lets the scale spring back on release while the colours ease. A native transition
  takes the duration of the state it lands in, so a button enabled again eases over the rest
  face's 200 ms, and with Reduce motion a release's colours take the hover timings, not 160 ms.
  The floating Latest pill is the same button with a radius of half its height.
- **GPUI.** The button keeps its pointer state and the change in progress in keyed state. It asks for
  an animation frame only while that change is unfinished, and samples it from the same tokens. A
  GPUI test checks that a window with a button at rest asks for no more frames than an empty one,
  and that the frames stop once a hover settles.
  - GPUI can't scale a div, so a press shrinks the face toward its middle and the label keeps its
    size. This is a `shortcut:` in the code.

Controls that aren't buttons take the same hover timing and focus ring through NativeShell's
`ui::control::Pressable`: the section tabs, radios, the work disclosure and similar controls. They
tint and don't sink, since only buttons scale. In GPUI those controls are GPUI Kit's own; the
shell's theme gives them Buttons v2's ring colour, and they keep Kit's hover.
