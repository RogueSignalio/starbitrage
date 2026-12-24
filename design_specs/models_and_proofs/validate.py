#!/usr/bin/env python3
"""Validate the recipe book: schema checks, DAG integrity, consensus hash, dependency tree."""

import json
import hashlib
import sys
from collections import Counter

def load_book(path="thing-library.json"):
    with open(path) as f:
        return json.load(f)

def validate(book):
    things = book["things"]
    thing_map = {t["id"]: t for t in things}
    errors = []

    # 1. Duplicate IDs
    ids = [t["id"] for t in things]
    dupes = [id for id, count in Counter(ids).items() if count > 1]
    for d in dupes:
        errors.append(f"DUPLICATE ID: {d}")

    # 2. Required fields
    for t in things:
        for field in ["id", "type", "name", "properties"]:
            if field not in t:
                errors.append(f"MISSING FIELD: {t.get('id', '???')} missing '{field}'")
        if "size_msqu" not in t.get("properties", {}):
            errors.append(f"MISSING size_msqu: {t['id']}")

    # 3. Recipe structure
    for t in things:
        r = t.get("recipe")
        if r is None:
            continue
        if not isinstance(r.get("process"), list):
            errors.append(f"SCHEMA: {t['id']} recipe.process must be an array")
        if "components" not in r:
            errors.append(f"SCHEMA: {t['id']} recipe missing 'components'")
        if "inputs" in r:
            errors.append(f"STALE: {t['id']} recipe has old 'inputs' key (should be 'components')")

    # 4. Dangling references
    for t in things:
        r = t.get("recipe")
        if r and r.get("components"):
            for comp in r["components"]:
                if comp["thing"] not in thing_map:
                    errors.append(f"DANGLING: {t['id']} needs '{comp['thing']}' (not in book)")

    # 5. DAG cycle check
    def check_cycles(tid, visited, stack):
        visited.add(tid)
        stack.add(tid)
        t = thing_map.get(tid)
        if t and t.get("recipe") and t["recipe"].get("components"):
            for comp in t["recipe"]["components"]:
                dep = comp["thing"]
                if dep in stack:
                    return f"CYCLE: {tid} -> {dep}"
                if dep in thing_map and dep not in visited:
                    result = check_cycles(dep, visited, stack)
                    if result:
                        return result
        stack.discard(tid)
        return None

    visited = set()
    for t in things:
        if t["id"] not in visited:
            cycle = check_cycles(t["id"], visited, set())
            if cycle:
                errors.append(cycle)

    return errors

def compute_hash(things):
    sorted_things = sorted(things, key=lambda t: t["id"])
    canonical = json.dumps(sorted_things, sort_keys=True, separators=(",", ":"), ensure_ascii=True)
    return hashlib.sha256(canonical.encode("utf-8")).hexdigest()

def compute_depth(thing_map):
    cache = {}
    def depth(tid):
        if tid in cache:
            return cache[tid]
        t = thing_map.get(tid)
        if not t or not t.get("recipe") or not t["recipe"].get("components"):
            cache[tid] = 0
            return 0
        d = 1 + max(
            (depth(c["thing"]) for c in t["recipe"]["components"] if c["thing"] in thing_map),
            default=0,
        )
        cache[tid] = d
        return d
    return depth

def all_deps(tid, thing_map, seen=None):
    if seen is None:
        seen = set()
    if tid in seen:
        return seen
    seen.add(tid)
    t = thing_map.get(tid)
    if t and t.get("recipe") and t["recipe"].get("components"):
        for comp in t["recipe"]["components"]:
            all_deps(comp["thing"], thing_map, seen)
    return seen

def main():
    path = sys.argv[1] if len(sys.argv) > 1 else "thing-library.json"
    book = load_book(path)
    things = book["things"]
    thing_map = {t["id"]: t for t in things}

    print(f"Recipe Book: {path}")
    print(f"Things: {len(things)}")
    print(f"Types: {dict(Counter(t['type'] for t in things))}")
    print()

    # Validate
    errors = validate(book)
    if errors:
        print(f"❌ {len(errors)} ERRORS:")
        for e in errors:
            print(f"  ⚠ {e}")
        sys.exit(1)
    else:
        print("✅ Validation passed — no cycles, no dangling refs, schema ok")

    # Hash
    h = compute_hash(things)
    print(f"📋 Recipe book hash: {h}")
    print()

    # Tech tree
    depth = compute_depth(thing_map)
    print("=== TECH TREE ===")
    for t in sorted(things, key=lambda x: (depth(x["id"]), x["id"])):
        d = depth(t["id"])
        marker = "⛏ " if d == 0 else "▸" * d + " "
        print(f"  {d} | {marker}{t['id']} [{t['type']}]")
    print()

    # Scout ship deps
    if "scout-ship" in thing_map:
        deps = all_deps("scout-ship", thing_map)
        base = sorted(tid for tid in deps if not thing_map.get(tid, {}).get("recipe"))
        print(f"=== SCOUT SHIP ===")
        print(f"Depth: {depth('scout-ship')}")
        print(f"Total unique deps: {len(deps)}")
        print(f"Base resources: {base}")

if __name__ == "__main__":
    main()
