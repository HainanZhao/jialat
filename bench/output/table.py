from itertools import groupby

def table(rows):
    def changes(key):
        return sum(a[key] != b[key] for a, b in zip(rows, rows[1:]))

    shared = [k for k in rows[0] if changes(k) < max(1, len(rows) // 3)]
    columns = sorted(rows[0].keys() - set(shared))
    groups = []
    for keys, items in groupby(rows, lambda row: {k: row[k] for k in shared}):
        groups.append(dict(fields=keys, rows=[[r[k] for k in columns] for r in items]))
    return dict(columns=columns, groups=groups)

print(json.dumps(table(errors), ensure_ascii=False, separators=(",", ":")))
