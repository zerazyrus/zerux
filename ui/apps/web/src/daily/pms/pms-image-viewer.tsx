import { openUrl } from "../open-url";
import { ChevronLeft, ChevronRight, ExternalLink } from "lucide-react";
import { pmsText } from "./pms-text";
import { Button } from "~/components/ui/button";
import { Dialog, DialogPopup, DialogDescription, DialogTitle } from "~/components/ui/dialog";

type PmsImage = { name: string; url: string };

/** Ticket attachments shown large in the app; ←/→ step through them. */
export function PmsImageViewer({
  images,
  index,
  onIndexChange,
}: {
  images: PmsImage[];
  index: number | null;
  onIndexChange: (index: number | null) => void;
}) {
  const image = index === null ? null : images[index];
  const step = (delta: number): void => {
    if (index !== null) {
      onIndexChange((index + delta + images.length) % images.length);
    }
  };
  return (
    <Dialog open={image !== null} onOpenChange={(open) => !open && onIndexChange(null)}>
      <DialogPopup
        className="max-w-6xl gap-3 p-4"
        closeButtonSize="icon-sm"
        onKeyDown={(event) => {
          if (images.length > 1 && event.key === "ArrowLeft") {
            step(-1);
          } else if (images.length > 1 && event.key === "ArrowRight") {
            step(1);
          }
        }}
      >
        <div className="flex items-center gap-2 pr-8">
          <DialogTitle className="min-w-0 flex-1 truncate text-sm">{image?.name}</DialogTitle>
          {images.length > 1 && index !== null ? (
            <span className="text-xs text-muted-foreground tabular-nums">
              {index + 1}/{images.length}
            </span>
          ) : null}
          <Button variant="ghost" size="sm" onClick={() => image && openUrl(image.url)}>
            <ExternalLink />
            {pmsText("Open in browser")}
          </Button>
        </div>
        <DialogDescription className="sr-only">{pmsText("Images")}</DialogDescription>
        <div className="relative flex min-h-0 flex-1 items-center justify-center">
          {image ? (
            <img
              src={image.url}
              alt={image.name}
              className="max-h-[calc(100vh-10rem)] max-w-full rounded-md object-contain"
            />
          ) : null}
          {images.length > 1 ? (
            <>
              <Button
                variant="glass"
                size="icon"
                className="absolute left-1"
                aria-label={pmsText("Previous image")}
                onClick={() => step(-1)}
              >
                <ChevronLeft />
              </Button>
              <Button
                variant="glass"
                size="icon"
                className="absolute right-1"
                aria-label={pmsText("Next image")}
                onClick={() => step(1)}
              >
                <ChevronRight />
              </Button>
            </>
          ) : null}
        </div>
      </DialogPopup>
    </Dialog>
  );
}
