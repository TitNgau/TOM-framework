"""Aggregate actual paired timing, resources and gates without substituting workloads."""
import argparse
import json
from pathlib import Path
from statistics import median


def read(path):
    return json.loads(path.read_text()) if path.is_file() else None


def resource(samples):
    def gpu_peak(field):
        measurements=[row["system_gpu"][field] for row in samples if field in row.get("system_gpu",{})]
        return max(measurements) if measurements else None
    return dict(
        samples=len(samples),
        peak_tree_rss_bytes=max((sum(proc.get("rss_bytes",0) for proc in row.get("tree",[])) for row in samples),default=0),
        peak_tree_cpu_pct=max((sum(proc.get("cpu_pct",0) for proc in row.get("tree",[])) for row in samples),default=0),
        system_gpu_peak_pct=gpu_peak("Device Utilization %"),
        system_gpu_peak_in_use_bytes=gpu_peak("In use system memory"),
    ) if samples else None


def ratio(seconds, compare):
    return compare/seconds


def wordcut(root):
    rows=read(root/"paired-raw.json")
    if not rows:
        return None
    verified=read(root/"paired-summary.json") or {}
    groups={}
    for name in sorted({r["kind"] for r in rows}):
        trials=[r for r in rows if r["kind"]==name]
        measured={}
        for engine in ("tom","wordcut","direct"):
            details=[trial[engine] for trial in trials if engine in trial]
            if not details:
                continue
            seconds=[datum["seconds"] for datum in details]
            measured[engine]=dict(median=median(seconds),min=min(seconds),max=max(seconds),
                                  resource=resource([sample for d in details for sample in d.get("host",[])]))
        count=len(trials)
        factor=ratio(measured["tom"]["median"],measured["wordcut"]["median"])
        groups[name]=dict(rounds=count,seconds=measured,throughput_ratio=factor,
                          product_gate_met=(factor>=1) if count>=3 and name in verified else None,
                          framework_seconds_above_direct=(measured["tom"]["median"]-measured["direct"]["median"])
                          if "direct" in measured else None)
    return groups


def video(root, rate, frame_count):
    evidence=read(root/"formal-trials.json")
    if not evidence:
        return None
    ours=median(row["tom_seconds"] for row in evidence)
    direct=median(row["direct_seconds"] for row in evidence)
    throughput=frame_count/ours
    gate=30 if rate==30 else 45
    return dict(trials=evidence,median_tom_seconds=ours,median_direct_seconds=direct,throughput_fps=throughput,
                mature_backend_ratio=ratio(ours,direct),absolute_gate_met=throughput>=gate,
                relative_gate_met=(ratio(ours,direct)>=.95) if len(evidence)>=3 else None)


def audio(root):
    measured=read(root/"audio-pairs.json") or []
    trials=[row for row in measured if row["tom"]["request"]["file"].startswith("audio-formal-")]
    if not trials:
        return None
    ours=median(row["tom"]["seconds"] for row in trials)
    direct=median(row["direct"]["seconds"] for row in trials)
    return dict(trials=trials,median_tom_seconds=ours,median_direct_seconds=direct,absolute_gate_met=ours<=90,
                mature_backend_ratio=ratio(ours,direct),
                relative_gate_met=(ratio(ours,direct)>=.95) if len(trials)>=3 else None)


def run(projects, formal, output):
    matrix=read(formal/"picture-matrix/matrix-summary.json")
    if matrix:
        for item in matrix.values():
            item["relative_gate_met"]=(item["ratio"]>=.95) if len(item["rounds"])>=3 else None
    jobs=formal/"run-state.tsv"
    info=dict(wordcut=wordcut(formal/"wordcut"),uhd30=video(projects/"encode30-full",30,163440),
              uhd60=video(projects/"encode60-full",60,39600),audio32=audio(projects/"audio32-full"),
              picture_matrix=matrix,run_state=jobs.read_text().splitlines() if jobs.is_file() else None)
    output.write_text(json.dumps(info,indent=2)+"\n")


if __name__=="__main__":
    args=argparse.ArgumentParser(description=__doc__)
    for name in ("projects","formal","output"):
        args.add_argument(name,type=Path)
    choice=args.parse_args()
    run(choice.projects.resolve(),choice.formal.resolve(),choice.output.resolve())
