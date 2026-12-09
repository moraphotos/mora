"""Mora Filter SDK: write a darkroom filter in ~30 lines.

Drop a .py file into the GPU node's `custom_filters/` directory. It is hot-reloaded on change and shows up
in `/v1/manifest` and as a stage in `POST /v1/darkroom/pipeline` ({"plugin": "<id>", "params": {...}}).

    from mora_plugin_sdk import mora_filter, slider

    @mora_filter(id="fade", name="Fade", controls=[slider("amount", "Amount", 0, 1, 0.3)])
    def fade(img, params, ctx):
        return img * (1 - params["amount"]) + 0.5 * params["amount"]

Contract: `img` is float32 HxWx3 sRGB-encoded in [0, 1]; `params` arrives merged with control defaults;
`ctx` carries `film_stock`, `film_name`, `exif`, `mode`, `scale` (pixel scale vs a 1440 px preview, so
radii look identical in preview, export and 100 % crops) and `frame_number`. Return a float32 HxWx3 array
(size may change, e.g. borders).
"""

from __future__ import annotations


def slider(key, label, min=0.0, max=1.0, default=0.0, step=0.01):
    return {"key": key, "type": "slider", "label": label, "min": min, "max": max, "default": default, "step": step}


def select(key, label, options, default=None):
    opts = [o if isinstance(o, dict) else {"value": o, "label": str(o).replace("_", " ").title()} for o in options]
    return {"key": key, "type": "select", "label": label, "options": opts, "default": default or opts[0]["value"]}


def toggle(key, label, default=False):
    return {"key": key, "type": "toggle", "label": label, "default": default}


def color(key, label, default="#ffffff"):
    return {"key": key, "type": "color", "label": label, "default": default}


def mora_filter(*, id, name, controls=(), description="", version="1.0"):
    def wrap(fn):
        fn.mora_filter = {"id": id, "name": name, "version": version, "controls": list(controls),
                          "description": description or (fn.__doc__ or "").strip().split("\n")[0]}
        return fn
    return wrap
