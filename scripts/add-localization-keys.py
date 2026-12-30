#!/usr/bin/env python3
"""Add UI localization keys to every assets/localization/*.xml.

Usage: python3 scripts/add-localization-keys.py keys.json

keys.json maps key -> {language file stem -> text}, e.g.
  {"ui_example": {"English": "Example {0}", "German": "Beispiel {0}", ...}}

Every language file must be covered for every key (100% coverage is
the goal; check-localization.py only warns on gaps, this refuses to
create them). Existing keys with the same text are left alone; an
existing key with different text is an error, never overwritten.
{0}/{1} placeholders must match the English text. Rows are appended
before </Table> in the existing Table/Row/Cell layout.
"""
import glob
import json
import re
import sys
import xml.sax.saxutils as saxutils

ROOT = __file__.rsplit("scripts", 1)[0] or "./"


def main() -> int:
    if len(sys.argv) != 2:
        print(__doc__)
        return 2
    with open(sys.argv[1], encoding="utf-8") as f:
        new_keys = json.load(f)
    paths = sorted(glob.glob(ROOT + "assets/localization/*.xml"))
    languages = {p.rsplit("/", 1)[-1][:-4]: p for p in paths}
    errors = []
    for key, texts in new_keys.items():
        missing = sorted(set(languages) - set(texts))
        extra = sorted(set(texts) - set(languages))
        if missing:
            errors.append(f"{key}: missing languages {missing}")
        if extra:
            errors.append(f"{key}: unknown languages {extra}")
        english = texts.get("English", "")
        want = sorted(re.findall(r"\{\d+\}", english))
        for lang, text in texts.items():
            if sorted(re.findall(r"\{\d+\}", text)) != want:
                errors.append(f"{key}/{lang}: placeholders differ from English")
    if errors:
        print("\n".join(errors))
        return 1
    for lang, path in languages.items():
        with open(path, encoding="utf-8") as f:
            content = f.read()
        rows = []
        for key, texts in new_keys.items():
            marker = f"<Cell>{key}</Cell>"
            if marker in content:
                row = (
                    f"\t<Row>\n\t\t<Cell>{key}</Cell>\n\t\t<Cell/>\n"
                    f"\t\t<Cell>{saxutils.escape(texts[lang])}</Cell>\n\t</Row>\n"
                )
                if row not in content:
                    print(f"{lang}: {key} exists with different text; refusing")
                    return 1
                continue
            rows.append(
                f"\t<Row>\n\t\t<Cell>{key}</Cell>\n\t\t<Cell/>\n"
                f"\t\t<Cell>{saxutils.escape(texts[lang])}</Cell>\n\t</Row>\n"
            )
        if rows:
            if not content.rstrip().endswith("</Table>"):
                print(f"{lang}: no closing </Table>; refusing")
                return 1
            content = content.rstrip()[: -len("</Table>")] + "".join(rows) + "</Table>\n"
            with open(path, "w", encoding="utf-8") as f:
                f.write(content)
            print(f"{lang}: added {len(rows)} key(s)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
