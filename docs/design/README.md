# How the window looks

Window and tray design, approved by the maintainer on 2026-12-28. The pictures are **mockups**, not screenshots of a program. See the [guide](../guide.md) for current controls.

![Displays page and tray panel, dark](displays-dark.png)
![Home Assistant page, light](home-assistant-light.png)

## The idea

The window shows what the program does: the PC, its cables and its screens. **The live connection is lit, everything else is quiet.** One warm light on deep
petrol, like a screen in a dark room. The same picture, smaller, is the tray panel.

- The map comes from the real configuration: one to many outputs, long names, clones of a connection type. More than four outputs scroll or shrink; test it.
- It shows what **Windows sends**, never which input the monitor shows. The same honesty holds for text: "Connected to broker", because the program cannot
  see Home Assistant.
- One authored movement: on a switch, the light runs along the cable to the screen (about 250 ms) once Windows has confirmed it, never before. Nothing else
  moves for decoration. Follow the Windows setting that turns animations off.

## Colour

| | Dark | Light |
|---|---|---|
| Window, side | `#0d272d`, `#0a2025` | `#f5f9f8`, `#e6efee` |
| Raised, line | `#143840`, `#21484f` | `#ffffff`, `#c4d6d6` |
| Text, quiet text | `#e9f4f3`, `#9dbcbd` | `#0c2a30`, `#466569` |
| Lit, text on lit | `#ffb27d`, `#351704` | `#b9480f`, `#ffffff` |
| Good | `#7fdcb0` | `#12734c` |

Lit means: live, chosen, or the one main button. Problems get their own colour, an icon and a sentence. Never colour alone. Text contrast is at least 4.5:1.
Follow the Windows light or dark setting, and its high contrast themes.

## Type, shape and behaviour

- The Windows system font. 25 for the page title, 15 for headings, 14 for text, 13 for details. Numbers in equal width.
- Corners 7 to 11, one icon set with one line weight. No gradients, glass or glow.
- Left click on the tray icon opens the panel, right click a normal Windows menu with the same actions.
- Every control has hover, keyboard focus, pressed, disabled and busy states. Buttons name what they do.
