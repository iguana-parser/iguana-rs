// The open rows of a tree view, kept from one parse result to the next. A row
// has the key of its node (`path_key` in the runtime's parse_tree/json.rs),
// which is the same for the node at the same place in the tree of another
// parse, whatever the display options are.

// A row of a tree view, as far as its expansion is concerned.
export interface TreeRow {
  id: number;
  pathKey: number;
  children: TreeRow[];
}

// The keys of the open rows of a tree, and of the closed rows above them.
export interface OpenRows {
  open: Set<number>;
  closedAbove: Set<number>;
}

// A row, and the rows above it.
interface Entry {
  row: TreeRow;
  parent: Entry | null;
}

// Calls `visit` for each row of `root` that has children.
function walk(root: TreeRow, visit: (entry: Entry) => void) {
  const stack: Entry[] = [{ row: root, parent: null }];
  while (stack.length > 0) {
    const entry = stack.pop()!;
    if (entry.row.children.length === 0) continue;
    visit(entry);
    for (const child of entry.row.children) stack.push({ row: child, parent: entry });
  }
}

// The open rows of `root`: the rows whose ids are in `open`.
export function openRows(root: TreeRow, open: ReadonlySet<number>): OpenRows {
  const rows: OpenRows = { open: new Set(), closedAbove: new Set() };
  const seen = new Set<TreeRow>();
  walk(root, (entry) => {
    if (!open.has(entry.row.id)) return;
    rows.open.add(entry.row.pathKey);
    for (let above = entry.parent; above && !seen.has(above.row); above = above.parent) {
      seen.add(above.row);
      if (!open.has(above.row.id)) rows.closedAbove.add(above.row.pathKey);
    }
  });
  return rows;
}

// The ids of the rows of `root` to open: the rows with the key of an open row
// of `rows`, and the rows above them that the tree of `rows` did not show,
// such as a wrapper. The rows under such a row would not be visible otherwise.
export function rowsToOpen(root: TreeRow, rows: OpenRows): Set<number> {
  const ids = new Set<number>();
  const seen = new Set<TreeRow>();
  walk(root, (entry) => {
    if (!rows.open.has(entry.row.pathKey)) return;
    ids.add(entry.row.id);
    for (let above = entry.parent; above && !seen.has(above.row); above = above.parent) {
      seen.add(above.row);
      const key = above.row.pathKey;
      if (!rows.open.has(key) && !rows.closedAbove.has(key)) ids.add(above.row.id);
    }
  });
  return ids;
}
