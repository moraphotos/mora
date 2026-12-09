"""Mora Plugin Protocol v1 — Python Worker SDK (zero external dependencies)."""

from __future__ import annotations

import json
import socket
import time
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any, Callable


class MoraPluginClient:
    """Thin HTTP client speaking Mora Plugin Protocol v1."""

    def __init__(self, server_url: str, manifest: dict[str, Any], worker_id: str | None = None):
        self.server_url = server_url.rstrip("/")
        self.manifest = manifest
        self.plugin_id: str = manifest["id"]
        self.capabilities: list[str] = manifest["capabilities"]
        self.worker_id = worker_id or f"{socket.gethostname()}-{self.plugin_id.split('.')[-1]}"

    @classmethod
    def from_manifest_file(
        cls,
        server_url: str,
        manifest_path: str | Path,
        worker_id: str | None = None,
    ) -> "MoraPluginClient":
        manifest = json.loads(Path(manifest_path).read_text(encoding="utf-8"))
        return cls(server_url=server_url, manifest=manifest, worker_id=worker_id)

    def _request(self, method: str, path: str, body: dict[str, Any] | None = None) -> Any:
        url = f"{self.server_url}{path}"
        data = json.dumps(body).encode("utf-8") if body is not None else None
        req = urllib.request.Request(
            url,
            data=data,
            method=method,
            headers={"Content-Type": "application/json", "Accept": "application/json"},
        )
        try:
            with urllib.request.urlopen(req, timeout=30) as resp:
                raw = resp.read().decode("utf-8")
                return json.loads(raw) if raw else None
        except urllib.error.HTTPError as exc:
            detail = exc.read().decode("utf-8", errors="replace")
            raise RuntimeError(f"Mora API {method} {path} failed ({exc.code}): {detail}") from exc

    def register(self) -> dict[str, Any]:
        return self._request("POST", "/api/v1/plugins/register", self.manifest)

    def claim_jobs(self, max_jobs: int = 1, lease_seconds: int = 120) -> list[dict[str, Any]]:
        return self._request(
            "POST",
            "/api/v1/jobs/claim",
            {
                "plugin_id": self.plugin_id,
                "worker_id": self.worker_id,
                "capabilities": self.capabilities,
                "max_jobs": max_jobs,
                "lease_seconds": lease_seconds,
            },
        )

    def heartbeat(self, job_id: str, lease_seconds: int = 120) -> dict[str, Any]:
        return self._request(
            "POST",
            f"/api/v1/jobs/{job_id}/heartbeat",
            {"worker_id": self.worker_id, "lease_seconds": lease_seconds},
        )

    def complete_job(self, job_id: str, result: dict[str, Any]) -> dict[str, Any]:
        return self._request(
            "POST",
            f"/api/v1/jobs/{job_id}/complete",
            {"worker_id": self.worker_id, "result": result},
        )

    def fail_job(self, job_id: str, error: str, retryable: bool = True) -> dict[str, Any]:
        return self._request(
            "POST",
            f"/api/v1/jobs/{job_id}/fail",
            {"worker_id": self.worker_id, "error": error, "retryable": retryable},
        )

    def create_review_proposal(
        self,
        *,
        vault_id: str,
        kind: str,
        target_asset_ids: list[str],
        payload: dict[str, Any],
        rationale: str,
        confidence: float | None = None,
    ) -> dict[str, Any]:
        return self._request(
            "POST",
            "/api/v1/reviews",
            {
                "vault_id": vault_id,
                "kind": kind,
                "target_asset_ids": target_asset_ids,
                "payload": payload,
                "rationale": rationale,
                "confidence": confidence,
                "created_by_plugin_id": self.plugin_id,
            },
        )

    def run_loop(
        self,
        handler: Callable[[dict[str, Any], "MoraPluginClient"], dict[str, Any]],
        *,
        poll_interval: float = 2.0,
        once: bool = False,
    ) -> int:
        """Register plugin and poll the Mora Pull Queue."""
        registered = self.register()
        print(
            f"[{self.plugin_id}] registered v{registered['version']} on {self.server_url} "
            f"(worker={self.worker_id})"
        )
        processed = 0
        while True:
            jobs = self.claim_jobs(max_jobs=1)
            for job in jobs:
                job_id = job["id"]
                try:
                    result = handler(job, self)
                    self.complete_job(job_id, result)
                    processed += 1
                    print(f"[{self.plugin_id}] completed job {job_id}")
                except Exception as exc:
                    self.fail_job(job_id, str(exc), retryable=True)
                    print(f"[{self.plugin_id}] failed job {job_id}: {exc}")
            if once:
                return processed
            if not jobs:
                time.sleep(poll_interval)
