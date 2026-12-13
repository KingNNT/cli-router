import { Check, ChevronsUpDown } from "lucide-react";
import { useState } from "react";
import { Button } from "@/components/ui/button";
import {
  Command,
  CommandEmpty,
  CommandInput,
  CommandItem,
  CommandList,
} from "@/components/ui/command";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";

type ProviderSelectProps = {
  label: string;
  value: string;
  /** Names of the providers that exist. */
  providers: readonly string[];
  onChange: (value: string) => void;
};

/**
 * Searchable provider picker. Lists only existing providers; a stale value
 * stays visible (marked) so it isn't silently changed.
 */
export function ProviderSelect({
  label,
  value,
  providers,
  onChange,
}: ProviderSelectProps) {
  const [open, setOpen] = useState(false);
  const stale = value !== "" && !providers.includes(value);
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <Button
          variant="outline"
          role="combobox"
          aria-expanded={open}
          aria-label={label}
          className="w-full justify-between font-normal"
        >
          <span className={value === "" ? "text-muted-foreground" : ""}>
            {value === ""
              ? "Select provider…"
              : stale
                ? `${value} (not configured)`
                : value}
          </span>
          <ChevronsUpDown className="opacity-50" aria-hidden />
        </Button>
      </PopoverTrigger>
      <PopoverContent className="w-(--radix-popover-trigger-width) p-0">
        <Command>
          <CommandInput placeholder="Search providers…" />
          <CommandList>
            <CommandEmpty>No provider found.</CommandEmpty>
            {providers.map((name) => (
              <CommandItem
                key={name}
                value={name}
                onSelect={() => {
                  onChange(name);
                  setOpen(false);
                }}
              >
                {name}
                <Check
                  aria-hidden
                  className={name === value ? "ml-auto" : "ml-auto opacity-0"}
                />
              </CommandItem>
            ))}
          </CommandList>
        </Command>
      </PopoverContent>
    </Popover>
  );
}
