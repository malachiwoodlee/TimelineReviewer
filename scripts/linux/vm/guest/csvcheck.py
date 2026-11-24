#!/usr/bin/env python3
"""csvcheck.py FILE: summarize an export from the app (UTF-8 with BOM, header row first).

Prints one line: rows=N tagged=T first_event=E first_line=L needle_rows=K
  rows         data rows (the header is not counted)
  tagged       rows whose Tag column reads True
  first_event  the Event column of the first data row (a sort check)
  first_line   the Line column of the first data row
  needle_rows  rows whose Detail column starts with "needle"
Exit status 1 when the file is missing or has no header.
"""
import csv
import sys


def xlsx(path):
    """csvcheck.py --xlsx FILE: open the workbook (a zip), count the rows of the first sheet's XML and
    the cells that mention "needle" (inline or shared strings). Prints rows=N (data rows, header
    excluded) needle_cells=K; exit 1 when it is not a readable workbook."""
    import re
    import zipfile

    try:
        with zipfile.ZipFile(path) as z:
            names = z.namelist()
            sheet = next((n for n in names if re.match(r"xl/worksheets/sheet\d+\.xml$", n)), None)
            if sheet is None:
                print("error=no worksheet in %s" % names[:8])
                return 1
            body = z.read(sheet).decode("utf-8", "replace")
            shared = z.read("xl/sharedStrings.xml").decode("utf-8", "replace") if "xl/sharedStrings.xml" in names else ""
    except (OSError, zipfile.BadZipFile) as e:
        print("error=%s" % e)
        return 1
    rows = len(re.findall(r"<row[ >]", body))
    needle = len(re.findall(r"needle", body)) + len(re.findall(r"needle", shared))
    print("rows=%d needle_cells=%d" % (max(rows - 1, 0), needle))
    return 0


def session(path):
    """csvcheck.py --session FILE: parse a TLE session file. The format (crates/sessions/src/lib.rs,
    to_json): {"SessionFiles":{"<full path of each open file>":[<tagged Line numbers>], ...}}, compact
    from the app, tab-indented in TLE's own samples. Prints one line per file:
    file=<path> tagged=<comma list>. Exit 1 when it is not that shape."""
    import json

    try:
        with open(path, encoding="utf-8-sig") as f:
            doc = json.load(f)
        files = doc["SessionFiles"]
        if not isinstance(files, dict):
            raise ValueError("SessionFiles is not an object")
        for p, lines in files.items():
            if not isinstance(lines, list) or not all(isinstance(n, int) for n in lines):
                raise ValueError("tagged lines of %s are not a list of integers" % p)
    except (OSError, ValueError, KeyError) as e:
        print("error=%s" % e)
        return 1
    for p, lines in files.items():
        print("file=%s tagged=%s" % (p, ",".join(str(n) for n in lines)))
    return 0


def main():
    if len(sys.argv) > 2 and sys.argv[1] == "--xlsx":
        return xlsx(sys.argv[2])
    if len(sys.argv) > 2 and sys.argv[1] == "--session":
        return session(sys.argv[2])
    try:
        with open(sys.argv[1], newline="", encoding="utf-8-sig") as f:
            rows = list(csv.reader(f))
    except OSError as e:
        print("error=%s" % e)
        return 1
    if not rows:
        print("error=empty file")
        return 1
    head, data = rows[0], rows[1:]
    col = {name: i for i, name in enumerate(head)}

    def cell(r, name):
        i = col.get(name)
        return r[i] if i is not None and i < len(r) else ""

    tagged = sum(1 for r in data if cell(r, "Tag") == "True")
    needle = sum(1 for r in data if cell(r, "Detail").startswith("needle"))
    first = data[0] if data else []
    print("rows=%d tagged=%d first_event=%s first_line=%s needle_rows=%d"
          % (len(data), tagged, cell(first, "Event"), cell(first, "Line"), needle))
    return 0


if __name__ == "__main__":
    sys.exit(main())
