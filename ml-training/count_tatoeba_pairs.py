"""
Tatoeba TSV/CSV dışa aktarımlarından (sentences.csv + links.csv veya doğrudan çift TSV)
ja-tr ve en-tr cümle çifti sayısını doğrular ve SPEC §5.3 uyumlu JSONL üretir.
"""

import argparse
import csv
import json
from pathlib import Path


def count_and_export(sentences_tsv: Path, links_tsv: Path, out_dir: Path | None) -> dict[str, int]:
    lang_by_id: dict[str, str] = {}
    text_by_id: dict[str, str] = {}
    with sentences_tsv.open("r", encoding="utf-8") as f:
        reader = csv.reader(f, delimiter="\t")
        for row in reader:
            if len(row) >= 3 and row[1] in ("jpn", "eng", "tur"):
                lang_by_id[row[0]] = row[1]
                text_by_id[row[0]] = row[2].strip()

    counts = {"ja-tr": 0, "en-tr": 0}
    seen: set[tuple[str, str]] = set()
    ja_rows: list[dict] = []
    en_rows: list[dict] = []

    with links_tsv.open("r", encoding="utf-8") as f:
        reader = csv.reader(f, delimiter="\t")
        for row in reader:
            if len(row) < 2:
                continue
            a, b = row[0], row[1]
            la, lb = lang_by_id.get(a), lang_by_id.get(b)
            if not la or not lb:
                continue
            if la in ("jpn", "eng") and lb == "tur":
                src_id, tr_id, src_code = a, b, ("ja" if la == "jpn" else "en")
            elif lb in ("jpn", "eng") and la == "tur":
                src_id, tr_id, src_code = b, a, ("ja" if lb == "jpn" else "en")
            else:
                continue

            pair_key = (src_id, tr_id)
            if pair_key in seen:
                continue
            seen.add(pair_key)

            key = f"{src_code}-tr"
            counts[key] += 1
            if out_dir is not None:
                rec = {
                    "schema_version": 2,
                    "page_id": f"tatoeba_{src_code}",
                    "region_id": f"tat_{src_id}_{tr_id}",
                    "source_lang": src_code,
                    "target_lang": "tr",
                    "style": "normal",
                    "context": [],
                    "text": text_by_id[src_id],
                    "target_text": text_by_id[tr_id],
                }
                (ja_rows if src_code == "ja" else en_rows).append(rec)

    if out_dir is not None:
        out_dir.mkdir(parents=True, exist_ok=True)
        for name, items in [("tatoeba_ja_tr.jsonl", ja_rows), ("tatoeba_en_tr.jsonl", en_rows)]:
            with (out_dir / name).open("w", encoding="utf-8") as fout:
                for it in items:
                    fout.write(json.dumps(it, ensure_ascii=False) + "\n")

    return counts


def main() -> None:
    p = argparse.ArgumentParser()
    p.add_argument("--sentences", type=Path, required=True)
    p.add_argument("--links", type=Path, required=True)
    p.add_argument("--out-dir", type=Path, default=None)
    args = p.parse_args()
    counts = count_and_export(args.sentences, args.links, args.out_dir)
    print(json.dumps(counts, ensure_ascii=False))


if __name__ == "__main__":
    main()
