"use client";

import {
  Select,
  SelectItem,
  SelectPopup,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { fileAnchor } from "@/lib/findings";

/** Jump list of the files with findings, for screens without the side list. */
export function FileJump({ files }: { files: { path: string; count: number }[] }) {
  const items = [
    { value: "", label: "Choose a file" },
    ...files.map(({ path, count }, index) => ({
      value: fileAnchor(index),
      label: `${path} (${count})`,
    })),
  ];
  return (
    <div className="lg:hidden">
      <span id="file-jump-label" className="mb-1 block text-sm font-medium">
        Jump to a file
      </span>
      <Select
        items={items}
        value=""
        onValueChange={(value) => {
          if (value) document.getElementById(value)?.scrollIntoView();
        }}
      >
        <SelectTrigger aria-labelledby="file-jump-label">
          <SelectValue />
        </SelectTrigger>
        <SelectPopup>
          {items.slice(1).map((item) => (
            <SelectItem key={item.value} value={item.value}>
              {item.label}
            </SelectItem>
          ))}
        </SelectPopup>
      </Select>
    </div>
  );
}
