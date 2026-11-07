"""Regenerate the Rust library seam fixture from the Python reference."""
import json, sys
from pathlib import Path
root = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(root / 'tools/music/daw'))
import library
index = json.loads((root / 'editor/core/tests/browser/small_index.json').read_text(encoding='utf8'))
queries = [['kick'], ['loop', 'bpm=120', 'n=7'], ['type=808', 'key=F', 'n=8'], ['instrument', 'n=3'], ['words=unlikelynomatch']]
items = []
for args in queries:
    kw = library.parse_cli_query(args)
    rows = library.find(**kw, index=index)
    items.append({'args': args, 'query': kw, 'rows': rows, 'table': library.table(rows, show_tune=bool(kw.get('key')))})
out = {'queries': items}
(root / 'editor/library/tests/seam_expected.json').write_text(json.dumps(out, ensure_ascii=False, indent=2) + '\n', encoding='utf8')
