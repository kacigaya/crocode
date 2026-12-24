export default function Loading() {
  return (
    <div role="status" aria-busy="true" className="space-y-8">
      <span className="sr-only">Loading…</span>
      <div aria-hidden="true" className="h-24 rounded-2xl border bg-card shadow-xs/5" />
      <div aria-hidden="true" className="h-80 rounded-2xl border bg-card shadow-xs/5" />
    </div>
  );
}
