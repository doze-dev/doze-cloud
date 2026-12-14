// S3's pages, drawn by the console in place of the generic ones: the list of buckets, a bucket (Objects, Properties, Permissions,
// Management), and the full-page forms and results of `?do=` (a create, a delete, an upload, a setting's edit).
import { lazy, type ReactNode } from "react";
import { type OwnPage, type OwnProps, registerOwn } from "../deep/registry";

type Page = (p: OwnProps) => ReactNode;
const page = <K extends string>(load: () => Promise<Record<K, Page>>, key: K): OwnPage => lazy(() => load().then((m) => ({ default: m[key] })));

registerOwn("s3", "buckets", {
  list: page(() => import("./buckets-list"), "BucketsList"),
  one: page(() => import("./bucket-page"), "BucketPage"),
  actions: {
    create: page(() => import("./bucket-create"), "BucketCreate"),
    delete: page(() => import("./bucket-danger"), "BucketDelete"),
    empty: page(() => import("./bucket-danger"), "BucketEmpty"),
    "empty-status": page(() => import("./bucket-danger"), "EmptyStatus"),
    "versioning-edit": page(() => import("./choice-edits"), "VersioningEdit"),
    "ownership-edit": page(() => import("./choice-edits"), "OwnershipEdit"),
    "bpa-edit": page(() => import("./choice-edits"), "BpaEdit"),
    "encryption-edit": page(() => import("./choice-edits"), "EncryptionEdit"),
    "website-edit": page(() => import("./choice-edits"), "WebsiteEdit"),
    "cors-edit": page(() => import("./document-edits"), "CorsEdit"),
    "policy-edit": page(() => import("./document-edits"), "PolicyEdit"),
    "tags-edit": page(() => import("./document-edits"), "TagsEdit"),
    "notification-create": page(() => import("./rule-creates"), "NotificationCreate"),
    "lifecycle-create": page(() => import("./rule-creates"), "LifecycleCreate"),
    upload: page(() => import("./upload"), "Upload"),
    "upload-status": page(() => import("./upload"), "UploadStatus"),
    "folder-create": page(() => import("./upload"), "FolderCreate"),
    object: page(() => import("./object-page"), "ObjectPage"),
    "object-copy": page(() => import("./object-copy"), "ObjectCopy"),
    "object-delete": page(() => import("./object-delete"), "ObjectDelete"),
    "object-delete-version": page(() => import("./object-delete"), "ObjectDeleteVersion"),
  },
});
