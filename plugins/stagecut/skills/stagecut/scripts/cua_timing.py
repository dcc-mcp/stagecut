"""Aggregate a serial DCC-CUA mouse transport log offline. Python 3.10+."""

import argparse
import json
import math
import sys
from collections import Counter
from dataclasses import dataclass
from datetime import datetime, timezone
from itertools import pairwise
from pathlib import Path


@dataclass(frozen=True)
class Request:
    line: int
    action: str
    start: datetime
    end: datetime
    elapsed_ms: float
    observed: bool
    validated: bool
    repeated: bool
    requested_drag_ms: float | None


def timestamp(value):
    if not isinstance(value, str):
        raise ValueError
    if value.endswith("Z"):
        value = value[:-1] + "+00:00"
    instant = datetime.fromisoformat(value)
    if instant.tzinfo is None:
        raise ValueError
    return instant.astimezone(timezone.utc)


def ms(end, start):
    return round((end - start).total_seconds() * 1000, 3)


def duration(value):
    if type(value) not in (int, float) or value < 0 or not math.isfinite(value):
        raise ValueError
    return value


def read_requests(path):
    """Discard the payload after comparing adjacent mouse attempts in memory."""
    requests = []
    previous_mouse = None
    stopped = False
    with path.open(encoding="utf-8-sig") as stream:
        for line, raw in enumerate(stream, 1):
            event = json.loads(raw)
            status = event["status"]
            if stopped:
                raise ValueError
            if "request" not in event:
                if status == "bound" and line == 1:
                    continue
                if status == "stopped" and requests:
                    stopped = True
                    continue
                raise ValueError

            payload = event["request"]
            action = payload["action"]
            if action not in ("click", "move", "drag", "snapshot"):
                raise ValueError
            if status not in ("observed", "failed"):
                raise ValueError
            start, end = timestamp(event["started_utc"]), timestamp(event["utc"])
            if end < start or (requests and start < requests[-1].end):
                raise ValueError
            elapsed = duration(event["elapsed"])
            drag_ms = None
            if action == "drag" and "duration_ms" in payload:
                drag_ms = duration(payload["duration_ms"])

            repeated = action in ("click", "drag") and payload == previous_mouse
            if action != "snapshot":
                previous_mouse = payload
            requests.append(
                Request(
                    line,
                    action,
                    start,
                    end,
                    elapsed * 1000,
                    status == "observed",
                    event.get("delivered") is True,
                    repeated,
                    drag_ms,
                )
            )
    if not requests:
        raise ValueError
    return requests


def distribution(samples):
    values = sorted(samples)
    n = len(values)
    result = {"count": n, "sum": round(math.fsum(values), 3)}
    for p in (50, 90, 95, 99, 100):
        key = "max" if p == 100 else f"p{p}"
        result[key] = round(values[math.ceil(n * p / 100) - 1], 3) if n else None
    return result


def summarize(rows, reviewed):
    mouse = [r for r in rows if r.action != "snapshot"]
    intervals = [ms(b.start, a.start) for a, b in pairwise(mouse)]
    gaps = [ms(b.start, a.end) for a, b in pairwise(rows)]
    total = ms(rows[-1].end, rows[0].start)
    spans = [ms(r.end, r.start) for r in rows]
    retries = None
    if reviewed is not None:
        retries = distribution(r.elapsed_ms for r in mouse if r.line in reviewed)
    return {
        "source_lines": [rows[0].line, rows[-1].line],
        "utc_span_ms": total,
        "between_requests_percent": round(100 * math.fsum(gaps) / total, 3)
        if total
        else None,
        "utc_in_requests_ms": round(math.fsum(spans), 3),
        "max_clock_difference_ms": round(
            max(abs(span - r.elapsed_ms) for span, r in zip(spans, rows)), 3
        ),
        "failed_requests": sum(not r.observed for r in rows),
        "validated_mouse_readbacks": sum(r.observed and r.validated for r in mouse),
        "action_start_intervals_ms": distribution(intervals),
        "between_requests_ms": distribution(gaps),
        "gaps_over_10s_ms": distribution(gap for gap in gaps if gap > 10_000),
        "mouse_transport_ms": distribution(r.elapsed_ms for r in mouse),
        "transport_by_action_ms": {
            op: distribution(r.elapsed_ms for r in rows if r.action == op)
            for op in ("click", "move", "drag", "snapshot")
        },
        "requested_drag_ms": distribution(
            r.requested_drag_ms for r in mouse if r.requested_drag_ms is not None
        ),
        "identical_click_or_drag_attempts": sum(r.repeated for r in mouse),
        "reviewed_retry_transport_ms": retries,
        "target_execution_ms": None,
        "measured_wait_ms": None,
    }


def checked_range(rows, section):
    """Bind a timing sidecar to physical JSONL lines and both UTC endpoints."""
    first, last = section["lines"]
    if type(first) is not int or type(last) is not int:
        raise ValueError
    if not rows[0].line <= first <= last <= rows[-1].line:
        raise ValueError
    part = rows[first - rows[0].line : last - rows[0].line + 1]
    if (
        timestamp(section["start"]) != part[0].start
        or timestamp(section["end"]) != part[-1].end
    ):
        raise ValueError
    if (
        "methods" in section
        and dict(Counter(r.action for r in part)) != section["methods"]
    ):
        raise ValueError
    return part


def analyze(events, timing=None, geometry=None):
    rows = read_requests(events)
    windows = {"entire_log": rows}
    reviewed = None
    metadata = {}
    if timing is not None:
        metadata = json.loads(timing.read_text(encoding="utf-8-sig"))
        if checked_range(rows, metadata["entire_log"]) != rows:
            raise ValueError
        if "first_input_to_geometry" in metadata:
            windows["first_input_to_geometry"] = checked_range(
                rows, metadata["first_input_to_geometry"]
            )
        if "reviewed_identical_retries" in metadata:
            labels = metadata["reviewed_identical_retries"]
            if not isinstance(labels, list) or any(type(n) is not int for n in labels):
                raise ValueError
            reviewed = set(labels)
            if len(reviewed) != len(labels) or not reviewed <= {
                r.line for r in rows if r.repeated
            }:
                raise ValueError

    report = {name: summarize(part, reviewed) for name, part in windows.items()}
    if geometry is not None:
        measured = timestamp(
            json.loads(geometry.read_text(encoding="utf-8-sig"))["measurement_utc"]
        )
        if (
            "first_native_measurement" in metadata
            and timestamp(metadata["first_native_measurement"]) != measured
        ):
            raise ValueError
        for name, part in windows.items():
            if measured < part[-1].end:
                raise ValueError
            report[name]["end_to_geometry_measurement_ms"] = ms(measured, part[-1].end)
    return report


class EvidenceParser(argparse.ArgumentParser):
    def error(self, message):
        self.exit(2, "Invalid arguments. See --help for usage.\n")


def main():
    parser = EvidenceParser(description=__doc__)
    parser.add_argument(
        "events", type=Path, help="serial DCC-CUA transport events.jsonl"
    )
    parser.add_argument(
        "--timing", type=Path, help="reviewed ranges and retry annotations"
    )
    parser.add_argument(
        "--geometry", type=Path, help="independent measurement timestamp"
    )
    args = parser.parse_args()
    try:
        report = analyze(args.events, args.timing, args.geometry)
        print(json.dumps(report, indent=2, allow_nan=False))
    except (OSError, ValueError, KeyError, TypeError, OverflowError, RecursionError):
        # Never echo paths, raw JSON, timestamps, input coordinates or error payloads.
        print(
            "Invalid or inconsistent transport evidence. Check files, ranges and clocks.",
            file=sys.stderr,
        )
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
