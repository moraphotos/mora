"""Byte-bounded LRU caches: RAM (OrderedDict) with optional local-SSD spill (.npy files)."""

from __future__ import annotations

import hashlib
import os
import threading
from collections import OrderedDict
from pathlib import Path

import numpy as np


def hkey(*parts) -> str:
    return hashlib.sha1("\x1f".join(map(str, parts)).encode()).hexdigest()


class ArrayCache:
    def __init__(self, ram_bytes: int, disk_dir: str | None = None, disk_bytes: int = 0):
        self.ram_bytes = ram_bytes
        self.disk_dir = Path(disk_dir) if disk_dir and disk_bytes else None
        self.disk_bytes = disk_bytes
        self._ram: OrderedDict[str, np.ndarray] = OrderedDict()
        self._used = 0
        self._lock = threading.Lock()
        self.hits = self.misses = self.disk_hits = 0
        if self.disk_dir:
            self.disk_dir.mkdir(parents=True, exist_ok=True)

    def get(self, key: str) -> np.ndarray | None:
        with self._lock:
            arr = self._ram.get(key)
            if arr is not None:
                self._ram.move_to_end(key)
                self.hits += 1
                return arr
        if self.disk_dir:
            f = self.disk_dir / f"{key}.npy"
            try:
                arr = np.load(f)
                os.utime(f)
                self.disk_hits += 1
                self._put_ram(key, arr)
                return arr
            except (FileNotFoundError, ValueError, OSError):
                pass
        self.misses += 1
        return None

    def put(self, key: str, arr: np.ndarray, disk: bool = True) -> np.ndarray:
        arr.setflags(write=False)  # stages must never mutate cached buffers
        self._put_ram(key, arr)
        if disk and self.disk_dir:
            threading.Thread(target=self._spill, args=(key, arr), daemon=True).start()
        return arr

    def _put_ram(self, key: str, arr: np.ndarray) -> None:
        if arr.nbytes > self.ram_bytes // 2:
            return
        with self._lock:
            old = self._ram.pop(key, None)
            if old is not None:
                self._used -= old.nbytes
            self._ram[key] = arr
            self._used += arr.nbytes
            while self._used > self.ram_bytes and self._ram:
                _, ev = self._ram.popitem(last=False)
                self._used -= ev.nbytes

    def _spill(self, key: str, arr: np.ndarray) -> None:
        f = self.disk_dir / f"{key}.npy"
        if f.exists():
            return
        tmp = f.with_suffix(f".{threading.get_ident()}.tmp")
        try:
            with open(tmp, "wb") as fh:
                np.save(fh, arr)
            os.replace(tmp, f)
        except OSError:
            tmp.unlink(missing_ok=True)
            return
        files = sorted(self.disk_dir.glob("*.npy"), key=lambda p: p.stat().st_mtime)
        total = sum(p.stat().st_size for p in files)
        for p in files:
            if total <= self.disk_bytes:
                break
            total -= p.stat().st_size
            p.unlink(missing_ok=True)

    def stats(self) -> dict:
        disk_n = len(list(self.disk_dir.glob("*.npy"))) if self.disk_dir else 0
        return {
            "ram_entries": len(self._ram),
            "ram_mib": round(self._used / 2**20, 1),
            "ram_budget_mib": round(self.ram_bytes / 2**20),
            "disk_entries": disk_n,
            "hits": self.hits,
            "disk_hits": self.disk_hits,
            "misses": self.misses,
        }
