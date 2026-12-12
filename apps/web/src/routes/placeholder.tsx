export function Placeholder({ title }: { title: string }) {
  return (
    <div className="space-y-2">
      <h1 className="font-semibold text-2xl">{title}</h1>
      <p className="text-muted-foreground">This screen is not built yet.</p>
    </div>
  );
}
