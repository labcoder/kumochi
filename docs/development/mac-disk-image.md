# Mac disk image

`cargo xtask mac-disk-image <Name.app> <new-file.dmg>` puts an app into the disk image a person
downloads. Opening the image shows one window: a sunrise with Kumo in it, the app on the left,
the Applications folder on the right and an arrow between them. The task takes any app folder
and copies it as it is. It signs nothing, notarizes nothing and doesn't change the app, so it
works on a [bundle](mac-dev-bundle.md) of either edition or on a stand-in.

The code is `xtask/src/mac_bundle/disk_image.rs` (the task) and `layout.rs` (the layout file).

## What the image holds

| On the volume | What it is |
|---|---|
| `<Name>.app` | The app, copied with `ditto`, which keeps the links, permissions and attributes a signature seals |
| `Applications` | A link to `/Applications` |
| `.background/background.tiff` | The picture, `assets/installer/mac-disk-image.tiff` |
| `.DS_Store` | The layout file: the window, the icon view and each icon's place |
| `.VolumeIcon.icns` | The app icon from `assets/icon`, shown beside the volume's name |

The volume is named after the app, HFS+, compressed (`UDZO`).

## The window

The numbers are constants at the top of `disk_image.rs`, measured against Finder on macOS 26:

- The window is 680 x 432 pt: 400 pt of picture under a 32 pt title bar. Toolbar, sidebar, path
  bar and status bar are off.
- Icons sit in 128 pt slots with their centres at (176, 238) and (504, 238). Finder draws the
  app's icon at about 102 pt inside its slot, and the names in 12 pt below.
- The picture is 2560 x 1600 pt, much larger than the window, so a window pulled larger still
  shows sky and never white. It carries no words. Finder kept the names black over the
  picture in dark appearance, so the sky behind and below them is light.

## The layout file

Finder reads how a folder's window opens from `.DS_Store`. `layout.rs` writes one with only
what this window needs: the window's bounds with every bar off (`bwsp`), the icon view's
settings with the picture's alias (`icvp`), the view's style (`icvl`, `vSrn`) and one place
(`Iloc`) for each icon. It writes no bookmark record and runs no Finder script.

The alias finds the picture by the volume's name and the picture's path alone, with no file
numbers or dates. So the file depends only on the volume's name, the item names and the
constants: the same window always gives the same bytes, and nothing has to be mounted to make
it. Reading a layout file back is therefore a comparison with what the writer makes, which
refuses a file with anything else in it.

The writer is pinned by one recorded file, `xtask/fixtures/disk-image-layout.bin`. It was made
with the Python libraries the `dmgbuild` tool uses (`ds_store` 1.3.4 and `mac_alias` 2.2.4) for
a volume named `Sample` holding `Sample.app` and `Applications`, with this window. A test writes
the same window and expects the same bytes. To change what the file holds, record a new file
with those libraries first, then change the writer until it matches.

A volume name must be 1 to 27 ASCII characters, and the records must fit one 4096-byte page;
the writer refuses anything else.

## The picture

`assets/installer/mac-disk-image.tiff` is one TIFF with two pictures of the same sky: 2560 x
1600 pixels at 72 dpi and 5120 x 3200 at 144 dpi. Finder picks the one that fits the display.
Both are stored with Deflate and the horizontal predictor in a single strip, which keeps a
smooth sky at about 0.4 MB for the pair. The image goes into the disk image byte for byte.

The picture's source isn't in the repository: it is drawn from Kumo's own shader with a
script and a headless browser. A new picture replaces the TIFF; keep both sizes, the two dpi
values and the colour profile.

## How it's built

```mermaid
flowchart LR
  A[app folder] --> S[stage: ditto the app, link Applications, write the picture, layout file and icon]
  S --> W[hdiutil create: a writable image of the staged folder]
  W --> F[mount it hidden, set the volume's custom-icon flag, unmount]
  F --> C[hdiutil convert: the compressed image]
  C --> K[mount it hidden and read-only, check, unmount]
```

Everything is staged in a private folder beside the new image, `<new-file>.work`, which is
removed at the end. Each mount is at a folder inside it with `-nobrowse`, so no window opens
and nothing appears in Finder or on the desktop. Each tool call ends after five minutes at
most. An image that fails its check is removed.

A run that is killed can leave the work folder, with an image still mounted in it. The next run
with the same output refuses to start. Unmount with `hdiutil detach <new-file>.work/volume`
(or `.work/check`), then delete the folder.

## The check, without a screen

After the build, the task mounts the finished image and refuses it unless:

- `.DS_Store` is byte for byte the layout file for this window;
- the picture and the volume icon are byte for byte the checked-in ones;
- the app folder is there, and `Applications` links to `/Applications`;
- the volume carries the custom-icon flag and is named after the app, which is how Finder
  finds the picture.

The Mac CI job runs this on a made-up app in its "Mac bundle task tests" step
(`cargo test -p xtask mac_bundle::`), and shows that a different window or volume name fails.

No test can show that Finder draws the window. After a change to the layout, the picture or
the constants, open one image on a Mac and look at it, in light and dark appearance.

## Signing and notarizing the image

Not built yet (OSC-2037). `mac-bundle --beta` already
[notarizes and staples the app](mac-dev-bundle.md#notarization), and that app goes into the
image unchanged. The image's own steps come after this task, in this order: sign the `.dmg`
with the Developer ID certificate, submit the `.dmg` to the notary, staple the `.dmg`. Stapling
adds a ticket to the image file and leaves the volume inside alone, so what the check read
stays true. The image must be final before it is signed.
