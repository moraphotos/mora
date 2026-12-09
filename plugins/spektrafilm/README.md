# `mora-plugin-spektrafilm`

Official out-of-process **Optical Film Darkroom** plugin for [Mora Photos](https://moraphotos.com), powered by [`andreavolpato/spektrafilm`](https://github.com/andreavolpato/spektrafilm) (81-wavelength physically-based spectral analog film emulsion, negative-to-print enlarger, halation, and silver-halide grain simulator).

## Why Out-of-Process?

- **License Integrity**: Upstream `spektrafilm` source code is licensed under **GPL-3.0**, and its spectral film profiles & LUTs are licensed under **CC BY-SA 4.0** (with custom preamble). Running `mora-plugin-spektrafilm` cleanly as a separate worker process over the open Mora Plugin Protocol preserves full license compliance and upstream attribution while keeping Mora Core decoupled.
- **GPU Offloading**: Run Mora Core on a quiet NAS while running `mora-plugin-spektrafilm` on a desktop GPU workstation or optional cloud compute node.

## Run Locally

```bash
python3 worker.py --server http://127.0.0.1:8080
```

Once registered, Mora's Web UI automatically reads `plugin.json`'s `ui_schema` and renders live film stock, print paper, halation, grain, and enlarger filtration controls.

## License & Attribution

- Plugin code: **GNU GPLv3** (`LICENSE`).
- Film profiles & LUTs: **CC BY-SA 4.0** — full credit to Andrea Volpato and contributors of `andreavolpato/spektrafilm`. Profiles/LUTs are never repackaged or sold as standalone closed-source packs.
