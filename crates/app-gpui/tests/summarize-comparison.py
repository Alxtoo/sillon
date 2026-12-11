"""Summarize the fixed comparison without removing valid outliers."""
import json, re, statistics, sys
from pathlib import Path
root = Path(sys.argv[1])
samples = json.loads((root / 'samples.json').read_text(encoding='utf-8-sig'))
assert len(samples) >= 12
valid = [s for s in samples if s['valid']]
assert len({s['before']['dpi'] for s in valid}) == 1
summary = {'states': {}, 'other': {}, 'invalid_samples': len(samples)-len(valid)}
for state in ('visible', 'minimized'):
    data = {}
    for frontend in ('slint', 'gpui'):
        rows = [s for s in valid if s['state']==state and s['frontend']==frontend]
        assert len(rows) >= 3 and len({s['pid'] for s in rows}) == len(rows)
        assert all(19 <= s['wall_seconds'] <= 25 and s['exit']==0 and not s['orphans'] for s in rows)
        data[frontend] = {
            'n': len(rows), 'app_runs': [s['cpu_percent'] for s in rows],
            'tree_runs': [s['tree_cpu_percent'] for s in rows],
            'helper_runs': [sum(h['cpu_percent'] for h in s['helpers']) for s in rows],
            'app_median': statistics.median(s['cpu_percent'] for s in rows),
            'tree_median': statistics.median(s['tree_cpu_percent'] for s in rows),
            'working_set_median_MiB': statistics.median(s['working_set_bytes'] for s in rows)/2**20,
        }
    data['delta_pp'] = data['gpui']['tree_median']-data['slint']['tree_median']
    data['gate'] = 'PASS' if data['delta_pp'] <= 1.0 else 'FAIL'
    summary['states'][state] = data
for frontend in ('slint', 'gpui'):
    rows = [s for s in valid if s['frontend']==frontend]
    startup = []
    for row in rows:
        logs = '\n'.join(p.read_text(encoding='utf-8') for p in (root/f"{frontend}-{row['state']}-{row['run']}"/'data/logs').glob('*.log'))
        pattern = r'GPUI first Presented ms=([\d.]+)' if frontend=='gpui' else r'startup mark what="window_visible" ms=([\d.]+)'
        found = re.search(pattern, logs)
        if found: startup.append(float(found[1]))
    scroll = [r['scroll_working_set_bytes']/2**20 for r in rows if 'scroll_working_set_bytes' in r]
    summary['other'][frontend] = {
        'startup_metric': 'main to S_OK Presented' if frontend=='gpui' else 'main to window_visible proxy',
        'startup_runs_ms': startup, 'startup_median_ms': statistics.median(startup) if startup else None,
        'external_visible_median_ms': statistics.median(r['visible_ms'] for r in rows),
        'scroll_working_set_runs_MiB': scroll, 'scroll_working_set_median_MiB': statistics.median(scroll),
    }
summary['scroll_memory_delta_percent'] = 100*(summary['other']['gpui']['scroll_working_set_median_MiB']/summary['other']['slint']['scroll_working_set_median_MiB']-1)
(root/'summary.json').write_text(json.dumps(summary,indent=2)+'\n')
print(json.dumps(summary,indent=2))
