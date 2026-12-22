"""Regenerate the Rust library seam fixture from the Python reference."""
import json, sys
from pathlib import Path
root = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(root / 'tools/music/daw'))
import library
index = json.loads((root / 'editor/core/tests/browser/small_index.json').read_text(encoding='utf8'))
# the app leaves instrument records out of a search (they can't be loaded as samples)
searched = {**index, 'samples': {k: v for k, v in index['samples'].items() if v.get('kind') != 'instrument'}}
queries = [['kick'], ['loop', 'bpm=120', 'n=7'], ['type=808', 'key=F', 'n=8'], ['instrument', 'n=3'], ['words=unlikelynomatch'],
           ['bright', 'punchy', 'drums', 'n=6'], ['fx', 'n=5', 'page=2'], ['pad', 'glassy', 'long', 'tail', 'n=4'],
           ['attack<0.05', 'tail>0.5', 'n=6'], ['kick', 'page=99']]
items = []
for args in queries:
    kw = library.parse_cli_query(args)
    got = library.search(**kw, index=searched)
    items.append({'args': args, 'query': kw, 'rows': got['rows'], 'total': got['total'], 'unused': got['unused'],
                  'table': library.table(got['rows'], show_tune=bool(kw.get('key')))})
out = {'queries': items}
(root / 'editor/library/tests/seam_expected.json').write_text(json.dumps(out, ensure_ascii=False, indent=2) + '\n', encoding='utf8')
