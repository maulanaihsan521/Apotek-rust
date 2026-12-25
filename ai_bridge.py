import json
import os
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent / "desktop"
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from app.core.archive import process, history, dashboard, restore

def main():
    command = sys.argv[1] if len(sys.argv) > 1 else ""
    if command == "analyze":
        paths = sys.argv[2:]
        if not paths:
            print(json.dumps({"error": "Pilih folder atau file."}))
            return
        try:
            data, key = process("ai", paths, lambda _: None, None)
        except Exception as exc:
            print(json.dumps({"error": str(exc)}))
            return
        print(json.dumps({"entry": key, "data": data}, default=str, ensure_ascii=False))
    elif command == "history":
        rows = []
        for item in history("ai"):
            rows.append({"id": item[0], "saved": item[1], "title": item[2], "items": item[3]})
        print(json.dumps(rows, default=str, ensure_ascii=False))
    elif command == "restore":
        key = int(sys.argv[2])
        weeks = int(sys.argv[3]) if len(sys.argv) > 3 else 4
        try:
            data = dashboard("ai", key, weeks)
        except Exception as exc:
            print(json.dumps({"error": str(exc)}))
            return
        print(json.dumps({"entry": key, "data": data}, default=str, ensure_ascii=False))
    else:
        print(json.dumps({"error": "Perintah tidak dikenal."}))

if __name__ == "__main__":
    main()