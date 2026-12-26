// SES's pages: the service's own page (the sent mail and the account), one sent message (`/resources/ses/sent/<id>`, the address
// doze-cloud logs for each send), and a template's Preview tab. Identities, configuration sets and the suppression list are the
// generic pages of their descriptors (crates/aws-console/src/resources/ses.rs).
import { lazy } from "react";
import { register, registerOwn, registerService } from "../deep/registry";

registerService("ses", lazy(() => import("./overview").then((m) => ({ default: m.Overview }))));
registerOwn("ses", "sent", { one: lazy(() => import("./message").then((m) => ({ default: m.MessagePage }))) });
register("ses", { preview: { page: lazy(() => import("./preview").then((m) => ({ default: m.TemplatePreview }))) } });
