import { T, useGT } from "gt-react";
import { Trash2Icon } from "lucide-react";
import type { ReactNode } from "react";

import { Badge } from "../ui/badge";
import { Button } from "../ui/button";
import { SharedTooltipTrigger } from "../ui/shared-tooltip";
import { RedactedSensitiveText } from "./RedactedSensitiveText";

export interface ProviderAccountRow {
  /** Null for the account in use while it is not saved. */
  readonly id: string | null;
  readonly email?: string | undefined;
  readonly active: boolean;
}

/** Every account of a provider that signs in to one at a time, each shown once. */
export function ProviderAccountList({
  accounts,
  disabled,
  canSelect,
  signOut,
  onSave,
  onSelect,
  onRemove,
}: {
  readonly accounts: readonly ProviderAccountRow[];
  readonly disabled: boolean;
  readonly canSelect: boolean;
  /** Shown beside the account in use. */
  readonly signOut: ReactNode;
  readonly onSave: () => void;
  readonly onSelect: (id: string) => void;
  readonly onRemove: (id: string) => void;
}) {
  const gt = useGT();
  return (
    <ul
      aria-label={gt`Accounts`}
      className="mt-3 mb-2 divide-y divide-border/60 overflow-hidden rounded-lg border border-border/60"
    >
      {accounts.map(({ id, email, active }) => (
        <li key={id ?? "unsaved"} className="flex min-h-11 items-center gap-2.5 py-1.5 pr-2 pl-3">
          <span
            aria-hidden
            className="grid size-6 shrink-0 place-items-center rounded-full bg-muted text-xs font-medium text-muted-foreground uppercase"
          >
            {email?.trim().charAt(0) || "?"}
          </span>
          <div className="flex min-w-0 flex-1 items-center gap-2">
            {email ? (
              <RedactedSensitiveText
                key={email}
                value={email}
                ariaLabel={gt`Toggle account email visibility`}
                revealTooltip={gt`Click to reveal email`}
                hideTooltip={gt`Click to hide email`}
                className="truncate text-xs"
              />
            ) : (
              <span className="truncate text-xs text-muted-foreground">
                <T>Unnamed account</T>
              </span>
            )}
            {active ? (
              <Badge variant="success" size="sm">
                <T>In use</T>
              </Badge>
            ) : null}
          </div>
          <div className="flex shrink-0 items-center gap-1">
            {id === null ? (
              <Button size="xs" variant="outline" disabled={disabled} onClick={onSave}>
                <T>Save account</T>
              </Button>
            ) : null}
            {active ? (
              signOut
            ) : id === null ? null : (
              <>
                <Button
                  size="xs"
                  variant="outline"
                  disabled={disabled || !canSelect}
                  onClick={() => onSelect(id)}
                >
                  <T>Select</T>
                </Button>
                <SharedTooltipTrigger
                  render={
                    <Button
                      size="icon-xs"
                      variant="ghost-destructive"
                      aria-label={gt`Remove account`}
                      disabled={disabled}
                      onClick={() => onRemove(id)}
                    >
                      <Trash2Icon />
                    </Button>
                  }
                  label={gt`Remove account`}
                />
              </>
            )}
          </div>
        </li>
      ))}
    </ul>
  );
}
