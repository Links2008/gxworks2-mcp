"""Offline regression cases for the Rust gxworks2-mcp core and legacy profiles. Python 3.11+.
Only generated, source-only GXW files are written. All retests are previews.
No external PLC, simulator, live trace, or native compilation is requested.
"""

import atexit
import hashlib
import itertools
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path


def sha(p):
    return hashlib.sha256(Path(p).read_bytes()).hexdigest()


class Client:
    def __init__(self, exe, root, profile="core"):
        self.root = Path(root).resolve()
        self.root.mkdir(parents=True, exist_ok=True)
        self.ids = itertools.count(1)
        env = {k: v for k, v in os.environ.items() if not k.upper().startswith("GXWORKS2_")}
        env.update(
            GXWORKS2_MCP_HOME=str(self.root / "home"),
            GXWORKS2_EVIDENCE_DIR=str(self.root / "evidence"),
            GXWORKS2_MCP_TRANSPORT="stdio",
            GXWORKS2_MCP_TOOL_PROFILE=profile,
            GXWORKS2_DISABLE_STAR_PROMPT="1",
            TEMP=str(self.root),
            TMP=str(self.root),
        )
        self.proc = subprocess.Popen(
            [str(Path(exe).resolve(strict=True))],
            cwd=self.root,
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
            encoding="utf-8",
        )
        atexit.register(self.close)
        self.info = self.request(
            "initialize",
            {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "offline-review", "version": "1.0"},
            },
        )["serverInfo"]
        self.request("notifications/initialized", {}, True)
        self.tools = {row["name"]: row for row in self.request("tools/list", {})["tools"]}

    def close(self):
        if self.proc.poll() is None:
            self.proc.stdin.close()
            try:
                self.proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()

    def request(self, method, params, notify=False):
        msg = {"jsonrpc": "2.0", "method": method, "params": params}
        if not notify:
            msg["id"] = next(self.ids)
        self.proc.stdin.write(json.dumps(msg) + "\n")
        self.proc.stdin.flush()
        if notify:
            return
        for line in self.proc.stdout:
            reply = json.loads(line)
            if reply.get("id") == msg["id"]:
                if "error" in reply:
                    return {"error": reply["error"]}
                return reply["result"]
        raise RuntimeError("Server stopped")

    def call(self, tool, **args):
        result = self.request("tools/call", {"name": tool, "arguments": args})
        if "error" in result:
            return result
        raw = result["content"][0]["text"]
        try:
            return json.loads(raw)
        except ValueError:
            return {"error": raw}

    def build(self, label, il, cpu="FX3U", **kw):
        path = str(self.root / (label + ".gxw"))
        r = self.call(
            "gx_build_ladder",
            cpu=cpu,
            path=path,
            il=il,
            dry_run=False,
            confirm=True,
            compile_native=False,
            **kw,
        )
        if not Path(path).exists():
            raise ValueError(str(r)[:400])
        return path


def adu(hex_data):
    data = bytes.fromhex(hex_data)
    crc = 0xFFFF
    for b in data:
        crc ^= b
        for _ in range(8):
            crc = (crc >> 1) ^ (0xA001 if crc & 1 else 0)
    return (data + crc.to_bytes(2, "little")).hex(" ").upper()


def subset(d, *keys):
    return {k: d[k] for k in keys if k in d}


def rejected(r):
    return bool(r.get("error")) or r.get("ok") is False


def guard(condition, label):
    if not condition:
        raise RuntimeError("Control failed: " + label)


def run(c):
    legacy = "gx_gxw_patch" not in c.tools
    names = {}

    def workspace(path):
        if path not in names:
            label = f"Review{len(names):02d}"
            result = c.call("gx_gxw_open", path=path, program="MAIN.Program.pou", import_into=label)
            guard(not rejected(result), "legacy import " + Path(path).name + " " + str(result.get("error")))
            names[path] = label
        return names[path]

    def call(tool, **args):
        if legacy:
            if tool in ("gx_diagnose_output", "gx_safety_audit", "gx_io_table_check"):
                args["name"] = workspace(args.pop("path"))
            elif tool in ("gx_baseline_drift", "gx_change_impact"):
                prior, current = (
                    ("baseline_path", "current_path")
                    if tool == "gx_baseline_drift"
                    else ("before_path", "after_path")
                )
                args["before_name"] = workspace(args.pop(prior))
                args["after_name"] = workspace(args.pop(current))
        return c.call(tool, **args)

    files = {}

    def build(name, il, **options):
        path = c.build(name, il, **options)
        scan = call("gx_project_scan", path=path)
        guard([ln["text"] for ln in scan["lines"]] == il.splitlines(), name + " readback")
        files[path] = sha(path)
        return path

    def preview(il):
        return call("gx_build_ladder", cpu="FX3U", dry_run=True, il=il)

    def audit(p, **opts):
        result = call("gx_safety_audit", path=p, **opts)
        guard("passed" in result, "audit")
        out = subset(result, "passed", "riskLevel", "warningCount", "blockerCount", "checks")
        out["codes"] = [item["code"] for item in result["blockers"]]
        out["coverage"] = result["coverage"]
        out["warnings"] = [item["code"] for item in result["warnings"]]
        return out

    def diagnose(p, **inputs):
        return subset(
            call("gx_diagnose_output", path=p, device="Y0", snapshot={"M8000": 1, "Y0": 0, **inputs}),
            "status",
            "requiredDevices",
            "missingDevices",
            "error",
        )

    def truth(p):
        r = call("gx_retest_run", path=p, baseline_path=p, outputs=["Y0"], confirm=False)
        if rejected(r):
            return {"error": r.get("error", "rejected")}
        guard(r["status"] == "preview" and r["executed"] is False, "retest preview")
        return {"expect": [s["expect"] for s in r["steps"]], "covered": r["coveredOutputs"]}

    def refs(p, d):
        return [
            subset(r, "instruction", "line", "kind", "implicit", "deviceComment")
            for r in call("gx_project_xref", path=p, device=d)["references"]
        ]

    def flow(p, d, **kw):
        f = call("gx_dataflow", path=p, device=d, **kw)
        return {
            "edges": [[r["from"], r["to"], r["kind"]] for r in f["edges"]],
            "hasFlowGaps": f["coverage"]["hasFlowGaps"],
            "multipleWriters": [x["device"] for x in f["multipleWriters"]],
            "assumedAddresses": [x.get("resolved") for x in f["indexAssumptions"]],
        }

    comments = {"X0": "Signal", "X7": "Permit", "Y0": "Result"}
    details = {}
    for name, pad in [("control", ""), ("inserted", "NOP\n")]:
        il = "LD X0\n" + pad + "OR X7\nOUT Y0\nEND"
        p = build("nop_" + name, il, device_comments=comments)
        details[name] = {
            "il": il,
            "audit": audit(p, critical_outputs=["Y0"], estop_devices=["X7"]),
            "diagnose": diagnose(p, X0=1, X7=0),
            "vectors": truth(p),
        }
    control = details["control"]
    guard(control["audit"]["passed"] is False and len(control["vectors"]["expect"]) == 4, "OR baseline")
    matrix = []
    for load, op in itertools.product(("LD", "LDI"), ("AND", "ANI", "OR", "ORI")):
        for location in ("plain", "between", "before_output"):
            parts = [load + " X0", op + " X1", "OUT Y0", "END"]
            if location != "plain":
                parts.insert(1 if location == "between" else 2, "NOP")
            il = "\n".join(parts)
            p = build(f"matrix_{len(matrix):02d}", il)
            rows = truth(p)
            seen = set()
            for v in rows.get("expect", []):
                seen.add((v.get("X0"), v.get("X1"), v.get("Y0")))
            correct = set()
            for a, b in itertools.product((0, 1), repeat=2):
                x = a if load == "LD" else 1 - a
                y = b if op in ("AND", "OR") else 1 - b
                correct.add((a, b, (x & y) if op in ("AND", "ANI") else (x | y)))
            matrix.append({"il": il, "location": location, "correct": seen == correct, "actual": rows})
    details["matrix"] = matrix
    details["matrixCorrect"] = {
        pos: sum(1 for r in matrix if r["location"] == pos and r["correct"])
        for pos in ("plain", "between", "before_output")
    }
    guard(details["matrixCorrect"]["plain"] == 8, "8 ordinary truth tables")
    assert all(x["correct"] for x in matrix), matrix
    padded = details["inserted"]
    assert "missing_estop_interlock" in padded["audit"]["codes"]
    assert padded["diagnose"] == control["diagnose"]
    assert "X0" in padded["diagnose"]["requiredDevices"]
    assert padded["vectors"] == control["vectors"]
    print("PASS 24 NOP truth tables, diagnosis and stop interlock")

    for il in [
        "LD X0\nOUT M0\nEND\nLD X1\nOUT Y0",
        "LD X0\nSET Y0\nEND\nLD X1\nRST Y0\nEND",
        "LD X0\nNOP\nEND",
        "LD X0\nOUT Y0 K10\nEND",
        "LD X0\nOUT T0 X1\nEND",
    ]:
        assert rejected(preview(il)), il
    for d in ("X1", "T0", "C0", "D0", "Y0"):
        for kw in [{"il": f"LD X0\nOUT {d}\nEND"}, {"rungs": [{"out": d, "logic": "X0"}]}]:
            result = call("gx_build_ladder", cpu="FX3U", dry_run=True, **kw)
            assert rejected(result) == (d != "Y0"), (kw, result)
    for d in ("T0 K10", "C0 K10", "C200 K80000"):
        assert not rejected(preview(f"LD X0\nOUT {d}\nEND")), d
    for dest, ok in [("D7998", True), ("D7999", False), ("D8511", False)]:
        assert rejected(preview(f"LD M8000\nDMOV K1 {dest}\nEND")) != ok, dest
    print("PASS END, FX3U coils, presets and register banks")

    for tag, op in [("word", "LD>"), ("double", "LDD>")]:
        p = build("compare_" + tag, op + " D0 K100\nOUT Y0\nEND")
        deps = call("gx_project_explain", path=p, device="Y0")["devices"][0]["conditions"][0]["dependsOn"]
        double = tag == "double"
        assert ("D1" in deps) == double and bool(refs(p, "D1")) == double
        assert bool(flow(p, "D1", direction="downstream")["edges"]) == double
        assert (diagnose(p, D0=0, D1=0)["status"] != diagnose(p, D0=0, D1=1)["status"]) == double
    p = build("compare_both", "LD X0\nANDD= D0 D10\nOUT Y0\nEND")
    assert {e[0] for e in flow(p, "Y0")["edges"]} == {"D0", "D1", "D10", "D11", "X0"}
    for op, width in (("MUL", 2), ("DIV", 2), ("DMUL", 4), ("DDIV", 4)):
        for dest in ("D20", "D20Z0"):
            last = "D" + str(19 + width)
            p = build(op + dest, f"LD M8000\n{op} D0 D10 {dest}\nMOV K1 {last}\nEND")
            assert len(refs(p, last)) == 2 and refs(p, last)[0]["implicit"]
            assert last in flow(p, last, indices={"Z0": 0})["multipleWriters"]
            report = audit(p)
            assert not report["passed"]
            if "Z0" in dest:
                assert "possible_indexed_overlap" in report["codes"]
                assert "indexed_write_range_unverified" in report["warnings"]
                assert last not in flow(p, last, indices={"Z0": width})["multipleWriters"]
    edge = build("negative_index", "LD M8000\nMUL D0 D10 D7999Z0\nMOV K1 D7999\nEND")
    assert not refs(edge, "D8000")
    shifted = flow(edge, "D7999", indices={"Z0": -1})
    assert "D7999" in shifted["multipleWriters"] and "D7999" in shifted["assumedAddresses"], shifted
    assert "D7999" not in flow(edge, "D7999", indices={"Z0": -2})["multipleWriters"]
    clipped = call("gx_dataflow", path=edge, device="D7999", indices={"Z0": 0})
    assert any(i.get("code") == "indexed_span_out_of_range" for i in clipped["unresolved"])
    print("PASS high-word dependencies, indexed and fixed result spans")

    source = "LD X0\nOUT Y0\nEND"
    base = build("plain", source)
    for j, (ins, expected) in enumerate(
        [
            ("OUT Y1", {"Y1"}),
            ("PLS Y1", {"Y1"}),
            ("PLF Y1", {"Y1"}),
            ("CMP D0 D2 Y1", {"Y1", "Y2", "Y3"}),
            ("MOV D0 K1Y4", {"Y4", "Y5", "Y6", "Y7"}),
        ]
    ):
        p = build("newout" + str(j), "LD X0\nOUT Y0\nLD X1\n" + ins + "\nEND")
        for before, after, code in [
            (base, p, "new_physical_output_write"),
            (p, base, "output_driver_removed"),
        ]:
            drift = call("gx_baseline_drift", baseline_path=before, current_path=after)
            assert (
                drift["riskLevel"] == "high"
                and {f["device"] for f in drift["findings"] if f["code"] == code} == expected
            ), drift
        assert call("gx_retest_plan", path=p, baseline_path=base)["riskLevel"] == "high"
    for d in ("X7", "X8", "YF", "X10", "Y400"):
        csv = "device,direction\nX0,input\nY0,output\n" + d + (",input" if d[0] == "X" else ",output")
        sheet = call("gx_io_table_check", path=base, io_csv=csv, spare_devices=[d])
        assert (sheet.get("consistent") is True) == (d in ("X7", "X10")), sheet
        if d not in ("X7", "X10"):
            assert call("gx_io_table_check", path=base, io_csv=csv)["invalidRows"]
    a, b = [
        build("comment" + str(i), source, device_comments={"X0": s, "Y0": "Motor"})
        for i, s in enumerate(("Start", "Stop"))
    ]
    impact = call("gx_change_impact", before_path=a, after_path=b)
    assert impact["commentsOnly"] and not impact["codeChanged"]
    assert impact["deviceCommentChanges"] == [{"device": "X0", "before": "Start", "after": "Stop"}]
    assert call("gx_retest_plan", baseline_path=a, path=b)["total"] == 1
    assert not call("gx_change_impact", before_path=a, after_path=a)["commentsOnly"]
    print("PASS physical output additions/removals, FX spare addresses and comment-only changes")

    for code, count, value in itertools.product(("01", "02"), ("01", "08"), ("01", "FF")):
        tx = adu("02" + code + "000000" + count)
        rx = adu("02" + code + "01" + value)
        samples = [{"at_ms": 0, "direction": "tx", "hex": tx}, {"at_ms": 10, "direction": "rx", "hex": rx}]
        res = call("gx_comm_diagnose", path=base, frames=samples, timeout_ms=50)
        invalid = count == "01" and value == "FF"
        assert res["normalResponses"] == int(not invalid)
        assert res["findingCounts"].get("response_padding", 0) == int(invalid)
    r = call("gx_fault_replay", path=base, device="Y0", csv="atMs,Y0\n0,0\n10,1\n20,0", expected=1)
    event = r["frames"][1]["singleFrameExcursions"][0]
    assert (
        event["uncertain"]
        and "insufficient_data" in event["uncertaintyReasons"]
        and not event["durationVerified"]
    )
    print("PASS Modbus FC01/02 padding and short recordings")

    if not legacy:
        changed = build("changed", "LD X1\nOUT Y0\nEND")
        current = call("gx_gxw_patch", path=changed, dry_run=True)
        op = [{"op": "replace", "target_id": current["instructions"][0]["id"], "il": "LD X2"}]
        for options in ({}, {"operations": op}):
            good = call("gx_gxw_patch", path=changed, source_sha256=sha(changed), dry_run=True, **options)
            stale = call("gx_gxw_patch", path=changed, source_sha256=sha(base), dry_run=True, **options)
            assert not rejected(good) and stale["code"] == "stale_source" and "previewId" not in stale, stale
        print("PASS stale patch page and preview")

    for n, reset in enumerate(["LD X1", "LDI X7\nAND X1", "LDI X7\nOR X1"]):
        p = build("latch" + str(n), "LD X0\nAND X7\nSET Y0\n" + reset + "\nRST Y0\nEND")
        report = audit(p, critical_outputs=["Y0"], estop_devices=["X7"])
        assert report["passed"] == (n == 2), report
        evidence = report["coverage"]["latchedOutputs"][0]
        assert not evidence["historyVerified"] and evidence["sets"] and evidence["resets"]
    spec = {
        "initial": "S0",
        "steps": [
            {"state": "S0", "transitions": [{"to": "S20", "when": "X0"}]},
            {"state": "S20", "transitions": [{"to": "S0", "when": "X1"}]},
        ],
    }

    def sfc(**opts):
        return call("gx_sfc_write", spec=spec, dry_run=True, **opts)

    # Legacy retains a separate spec-only tool. Its write tool requires a template.
    logic = call("gx_sfc_preview", spec=spec) if legacy else sfc()
    assert logic["specValid"] and not logic["templateChecked"] and logic["templateReady"] is None, logic
    missing = sfc(template_path=str(c.root / "does-not-exist.gxw"))
    assert (
        missing["specValid"]
        and not missing["ok"]
        and not missing["templateReady"]
        and not missing["nativeProcessCount"]
    )
    ladder = sfc(template_path=base)
    assert (
        ladder["templateChecked"]
        and not ladder["templateReady"]
        and "Block.Program.pou" in ladder["missingBlocks"]
    )
    template = Path(__file__).resolve().parents[2] / "compat/samples/S2.gxw"
    ready = sfc(template_path=str(template))
    assert ready["templateReady"] and ready["templateSha256"] == sha(template) and not ready["runnable"], (
        ready
    )
    assert sfc(template_path=str(template), source_sha256=sha(base))["code"] == "stale_source"
    print("PASS latch release conditions and SFC template readiness")
    models = [
        "FX3U",
        "FX3UC",
        "FX2N",
        "FX2NC",
        "FX3G",
        "FX3GC",
        "FX3GA",
        "FX3GE",
        "Q03UDV",
        "Q04UDV",
        "Q06UDV",
        "Q13UDV",
        "Q26UDV",
    ]
    for cpu in models:
        candidate = build("cpu_" + cpu, source, cpu=cpu)
        planned = call("gx_retest_plan", path=candidate, baseline_path=candidate)
        assert planned["ok"] and planned["total"] == 0, (cpu, planned)
        assert len(truth(candidate)["expect"]) == 2
        artifact = c.root / (cpu + "_marker.gxw")
        marker = call(
            "gx_runtime_check",
            path=candidate,
            action="preview",
            artifact_path=str(artifact),
            marker_start="D7300",
        )
        assert marker["ok"] and not artifact.exists(), (cpu, marker)
    print("PASS 13 CPU names, basic ladder readback, retest and marker previews")
    guard(all(sha(p) == h for p, h in files.items()), "source unchanged")
    print("PASS", len(files), "unchanged source files")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run without -O so regression assertions are active")
    with tempfile.TemporaryDirectory(prefix="gx-review-") as directory:
        cli = Client(sys.argv[1], directory, sys.argv[2] if len(sys.argv) > 2 else "core")
        try:
            run(cli)
        finally:
            cli.close()
