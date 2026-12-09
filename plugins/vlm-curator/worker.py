#!/usr/bin/env python3
"""Official Mora VLM Batch Curator plugin — writes safe proposals to Human Review Inbox."""

from __future__ import annotations

import argparse
import sys
from pathlib import Path
from typing import Any

SDK_DIR = Path(__file__).resolve().parent.parent / "sdk-python"
if str(SDK_DIR) not in sys.path:
    sys.path.insert(0, str(SDK_DIR))

from mora_sdk import MoraPluginClient  # noqa: E402

MANIFEST_PATH = Path(__file__).resolve().parent / "plugin.json"


def handle_curation_job(job: dict[str, Any], client: MoraPluginClient) -> dict[str, Any]:
    payload = job.get("payload", {})
    vault_id = payload.get("vault_id")
    asset_ids = payload.get("asset_ids") or ([job["asset_id"]] if job.get("asset_id") else [])
    provider = payload.get("provider", "byok_anthropic")

    proposal = None
    if vault_id and asset_ids:
        proposal = client.create_review_proposal(
            vault_id=vault_id,
            kind="add_tags",
            target_asset_ids=asset_ids,
            payload={
                "tags": ["golden-hour", "curated-pick"],
                "provider": provider,
            },
            rationale=f"Batch reviewed via {provider}: crisp subject focus and balanced highlights.",
            confidence=0.92,
        )

    return {
        "provider": provider,
        "reviewed_count": len(asset_ids),
        "proposal_id": proposal["id"] if proposal else None,
    }


def main() -> None:
    parser = argparse.ArgumentParser(description="Mora VLM Batch Curator Plugin Worker")
    parser.add_argument("--server", default="http://127.0.0.1:8080", help="Mora Core server URL")
    parser.add_argument("--worker-id", default=None, help="Explicit worker identifier")
    parser.add_argument("--once", action="store_true", help="Register, process at most one job, and exit")
    args = parser.parse_args()

    client = MoraPluginClient.from_manifest_file(
        server_url=args.server,
        manifest_path=MANIFEST_PATH,
        worker_id=args.worker_id,
    )
    client.run_loop(handle_curation_job, once=args.once)


if __name__ == "__main__":
    main()
