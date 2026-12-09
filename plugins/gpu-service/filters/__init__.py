"""Darkroom filter registry: built-in sRGB filters + hot-reloaded `custom_filters/*.py` (Mora Filter SDK)."""

from __future__ import annotations

import importlib.util
import os
import sys
import threading
from pathlib import Path

_HERE = Path(__file__).resolve().parent
for _cand in (_HERE.parent, _HERE.parent.parent / "sdk-python"):
    if (_cand / "mora_plugin_sdk").is_dir() and str(_cand) not in sys.path:
        sys.path.insert(0, str(_cand))

from mora_plugin_sdk import mora_filter  # noqa: E402,F401  (re-exported for built-ins)

CUSTOM_DIR = Path(os.environ.get("MORA_CUSTOM_FILTERS_DIR", _HERE.parent / "custom_filters"))

_custom: dict[str, tuple[int, list]] = {}
_errors: dict[str, str] = {}
_lock = threading.Lock()


def custom_filters() -> dict[str, tuple]:
    """{filter_id: (fn, mtime_ns)} — re-imports any file whose mtime changed since the last call."""
    with _lock:
        seen = set()
        for py in sorted(CUSTOM_DIR.glob("*.py")) if CUSTOM_DIR.is_dir() else []:
            if py.name.startswith("_"):
                continue
            seen.add(py.name)
            mtime = py.stat().st_mtime_ns
            if py.name in _custom and _custom[py.name][0] == mtime:
                continue
            try:
                spec = importlib.util.spec_from_file_location(f"mora_custom_filters.{py.stem}", py)
                mod = importlib.util.module_from_spec(spec)
                spec.loader.exec_module(mod)
                fns = [v for v in vars(mod).values() if callable(v) and hasattr(v, "mora_filter")]
                _custom[py.name] = (mtime, fns)
                _errors.pop(py.name, None)
                print(f"[mora-gpu] custom filter loaded: {py.name} -> {[f.mora_filter['id'] for f in fns]}")
            except Exception as exc:
                _custom[py.name] = (mtime, [])
                _errors[py.name] = f"{type(exc).__name__}: {exc}"
                print(f"[mora-gpu] custom filter {py.name} failed: {_errors[py.name]}")
        for gone in set(_custom) - seen:
            _custom.pop(gone)
            _errors.pop(gone, None)
        return {fn.mora_filter["id"]: (fn, mt) for mt, fns in _custom.values() for fn in fns}


def custom_errors() -> dict[str, str]:
    return dict(_errors)


def with_defaults(spec: dict, params: dict | None) -> dict:
    out = {c["key"]: c.get("default") for c in spec.get("controls", [])}
    out.update(params or {})
    return out
