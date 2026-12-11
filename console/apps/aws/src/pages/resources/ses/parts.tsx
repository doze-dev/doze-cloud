// What SES's pages share: a time as the list shows it, and a message's HTML in a frame of its own.
import { ImageOffIcon } from "lucide-react";
import { useState } from "react";
import { Button } from "@doze/ui/components/ui/button";
import { cn } from "@doze/ui/lib/utils";
import { framePath } from "./api";
import { frameHeight, remoteImages } from "./model";

/** `10 Dec, 09:14:03`: the day and the time, in this browser's zone. */
export function when(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return `${d.toLocaleDateString("en-GB", { day: "numeric", month: "short" })}, ${d.toLocaleTimeString("en-GB", { hour12: false })}`;
}

/** A message's HTML (its text when it has none), in a sandboxed frame: no script runs, nothing it links to opens here, and
 * images from the network load only after the person asks (the frame's own address carries the policy:
 * crates/aws-console/src/ses.rs). */
export function MailFrame({ id, html, testId = "mail-frame", className, fit = false }: { id: string; html: string | null; testId?: string; /** The frame's height (`h-[560px]` unless given). */ className?: string; /** As tall as the message about draws (frameHeight). */ fit?: boolean }) {
  const [images, setImages] = useState(false);
  const remote = remoteImages(html);
  return (
    <div className="grid gap-2">
      {remote > 0 && !images && (
        <div className="flex items-center gap-3 rounded-[var(--radius-field)] border bg-muted px-3 py-2 text-[13px] text-muted-foreground" data-testid="images-blocked">
          <ImageOffIcon aria-hidden className="size-4 shrink-0" />
          <span className="min-w-0 flex-1">{remote === 1 ? "One image from the network is" : `${remote} images from the network are`} blocked, so opening this message tells no one.</span>
          <Button size="sm" variant="outline" className="shrink-0 bg-card" onClick={() => setImages(true)} data-testid="images-show">Show images</Button>
        </div>
      )}
      <iframe
        key={images ? "images" : "plain"}
        title="The message"
        src={framePath(id, images)}
        sandbox="allow-popups allow-popups-to-escape-sandbox"
        referrerPolicy="no-referrer"
        className={cn("h-[560px] w-full rounded-[var(--radius-card)] border bg-white", className)}
        style={fit ? { height: frameHeight(html) } : undefined}
        data-testid={testId}
      />
    </div>
  );
}
