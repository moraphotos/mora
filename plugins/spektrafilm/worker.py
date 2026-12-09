#!/usr/bin/env python3
"""Official out-of-process Mora Darkroom Plugin powered by andreavolpato/spektrafilm (GPL-3.0)."""

from __future__ import annotations

import argparse
import importlib.util
import sys
from pathlib import Path
from typing import Any

# Allow running directly from the monorepo without pip install.
SDK_DIR = Path(__file__).resolve().parent.parent / "sdk-python"
if str(SDK_DIR) not in sys.path:
    sys.path.insert(0, str(SDK_DIR))

from mora_sdk import MoraPluginClient  # noqa: E402

MANIFEST_PATH = Path(__file__).resolve().parent / "plugin.json"


def has_spektrafilm_engine() -> bool:
    return importlib.util.find_spec("spektrafilm") is not None


def handle_darkroom_job(job: dict[str, Any], _client: MoraPluginClient) -> dict[str, Any]:
    params = job.get("payload", {})
    film_stock = params.get("film_stock", "kodak_portra_400")
    print_paper = params.get("print_paper", "kodak_endura_premier")
    engine_ready = has_spektrafilm_engine()

    # Phase 3 hooks the full 81-wavelength spectral negative -> print -> scan pipeline here.
    return {
        "engine": "spektrafilm",
        "engine_installed": engine_ready,
        "mode": "spectral_render" if engine_ready else "dry_run_skeleton",
        "applied_params": {
            "film_stock": film_stock,
            "print_paper": print_paper,
            "exposure_ev": params.get("exposure_ev", 0.0),
            "halation_strength": params.get("halation_strength", 0.22),
            "grain_scale": params.get("grain_scale", 1.0),
            "enlarger_y": params.get("enlarger_y", 0.0),
            "enlarger_m": params.get("enlarger_m", 0.0),
        },
        "attribution": "Optical film model & profiles by andreavolpato/spektrafilm (GPL-3.0 / CC BY-SA 4.0)",
    }


def main() -> None:
    parser = argparse.ArgumentParser(description="Mora SpektraFilm Optical Darkroom Plugin Worker")
    parser.add_argument("--server", default="http://127.0.0.1:8080", help="Mora Core server URL")
    parser.add_argument("--worker-id", default=None, help="Explicit worker identifier")
    parser.add_argument("--once", action="store_true", help="Register, process at most one job, and exit")
    args = parser.parse_args()

    client = MoraPluginClient.from_manifest_file(
        server_url=args.server,
        manifest_path=MANIFEST_PATH,
        worker_id=args.worker_id,
    )
    client.run_loop(handle_darkroom_job, once=args.once)


if __name__ == "__main__":
    main()
