"""
SPEC v2 §5.3 TranslationRequest şemasını ortak PROMPT_TEMPLATE.txt ile
QLoRA eğitim formatına (ChatML JSONL) dönüştürür.
"""

import argparse
import json
from pathlib import Path

TEMPLATE_PATH = Path(__file__).with_name("PROMPT_TEMPLATE.txt")


def load_templates() -> tuple[str, str]:
    raw = TEMPLATE_PATH.read_text(encoding="utf-8")
    sys_part, user_part = raw.split("[USER]\n", 1)
    system_prompt = sys_part.replace("[SYSTEM]\n", "", 1).strip()
    user_template = user_part.rstrip("\n")
    return system_prompt, user_template


def format_sample(row: dict, system_prompt: str, user_template: str) -> dict:
    ctx_lines = [
        f"- [{item['text']}] -> [{item['translation']}]"
        for item in row.get("context", [])[-3:]
    ]
    ctx_block = "\n".join(ctx_lines) if ctx_lines else "Yok"

    user_msg = user_template.format(
        source_lang=row["source_lang"],
        target_lang=row["target_lang"],
        style=row.get("style", "normal"),
        context_block=ctx_block,
        text=row["text"],
    )

    return {
        "messages": [
            {"role": "system", "content": system_prompt},
            {"role": "user", "content": user_msg},
            {"role": "assistant", "content": row["target_text"].strip()},
        ]
    }


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--input", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()

    system_prompt, user_template = load_templates()
    count = 0
    with args.input.open("r", encoding="utf-8") as fin, args.output.open(
        "w", encoding="utf-8"
    ) as fout:
        for line in fin:
            if not line.strip():
                continue
            row = json.loads(line)
            fout.write(
                json.dumps(
                    format_sample(row, system_prompt, user_template),
                    ensure_ascii=False,
                )
                + "\n"
            )
            count += 1

    print(f"Hazırlanan eğitim örneği: {count} -> {args.output}")


if __name__ == "__main__":
    main()
