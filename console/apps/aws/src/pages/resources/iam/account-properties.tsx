// The dashboard's account properties: what GetAccountProperties keeps, by namespace, and the dialog that adds or changes the
// properties of one namespace (PutAccountProperties takes one namespace a call, and has no way to remove a property).
import { PencilIcon, PlusIcon } from "lucide-react";
import { useState } from "react";
import { type DataColumn, DataTable } from "@doze/ui/components/app/data-table";
import { KeyValueEditor } from "@doze/ui/components/app/key-value-editor";
import { type KeyValueRow, newRow, rowsFrom } from "@doze/ui/components/app/key-values";
import { Button } from "@doze/ui/components/ui/button";
import { Input } from "@doze/ui/components/ui/input";
import { Skeleton } from "@doze/ui/components/ui/skeleton";
import { Field, SectionEdit, callKindOp } from "../../../kit";
import { byNamespace, type Namespace, propertiesInput, propertiesProblem } from "./account-model";
import { USERS, useRead, useRefresh } from "./api";
import { Card, Note } from "./parts";

type Row = { key: string; namespace: string; name: string; value: string };

export function AccountProperties() {
  const read = useRead<{ Properties?: Record<string, string> }>(USERS, "GetAccountProperties", {});
  const [editing, setEditing] = useState<string | null>(null);
  const groups = byNamespace(read.data?.Properties ?? {});
  const rows: Row[] = groups.flatMap((g) => g.rows.map((r) => ({ key: `${g.namespace}/${r.name}`, namespace: g.namespace, ...r })));
  const columns: DataColumn<Row>[] = [
    { id: "namespace", header: "Namespace", size: 200, accessorFn: (r) => r.namespace, cell: (c) => <span className="font-mono text-[13px] text-bright">{c.row.original.namespace}</span> },
    { id: "name", header: "Name", size: 240, accessorFn: (r) => r.name, cell: (c) => <span className="font-mono text-[13px] text-bright">{c.row.original.name}</span> },
    { id: "value", header: "Value", size: 360, accessorFn: (r) => r.value, cell: (c) => <span className="break-all">{c.row.original.value}</span> },
    { id: "edit", header: "", size: 90, enableSorting: false, accessorFn: () => "", cell: (c) => <Button type="button" variant="ghost" size="sm" onClick={() => setEditing(c.row.original.namespace)} aria-label={`Edit ${c.row.original.namespace}`} data-testid="property-edit"><PencilIcon /> Edit</Button> },
  ];
  return (
    <>
      <Card
        title="Account properties"
        lede="Settings of the account kept as namespace/name keys (GetAccountProperties). Each save changes the properties of one namespace."
        actions={<Button type="button" variant="outline" size="sm" className="bg-card" onClick={() => setEditing("")} data-testid="properties-add"><PlusIcon /> Add properties</Button>}
        testId="properties-card"
      >
        {read.isError ? (
          <p className="text-[13.5px] text-bad" data-testid="properties-error">GetAccountProperties was refused: {read.error.message}</p>
        ) : !read.data ? (
          <Skeleton className="h-20" />
        ) : rows.length === 0 ? (
          <Note testId="properties-none">The account has no properties. <span className="dim">AWS checks each value against the property&apos;s type; the properties and their types are not published, so doze-cloud keeps a value as text.</span></Note>
        ) : (
          <DataTable aria-label="Account properties" data={rows} columns={columns} rowId={(r) => r.key} maxHeight={360} />
        )}
      </Card>
      <PropertiesDialog namespace={editing} groups={groups} onOpenChange={(o) => !o && setEditing(null)} />
    </>
  );
}

/** Adds or changes the properties of one namespace. `namespace` is `""` for a new one, `null` when closed. */
function PropertiesDialog({ namespace, groups, onOpenChange }: { namespace: string | null; groups: Namespace[]; onOpenChange: (open: boolean) => void }) {
  return namespace === null ? null : <PropertiesForm key={namespace} namespace={namespace} groups={groups} onOpenChange={onOpenChange} />;
}

function PropertiesForm({ namespace, groups, onOpenChange }: { namespace: string; groups: Namespace[]; onOpenChange: (open: boolean) => void }) {
  const refresh = useRefresh();
  const held = (ns: string) => groups.find((g) => g.namespace === ns.trim())?.rows ?? [];
  const [ns, setNs] = useState(namespace);
  const [rows, setRows] = useState<KeyValueRow[]>(() => (namespace ? rowsFrom(held(namespace).map((r) => ({ key: r.name, value: r.value }))) : [newRow()]));
  const [tried, setTried] = useState(false);
  const [pending, setPending] = useState(false);
  const [failed, setFailed] = useState<unknown>(null);
  const plain = rows.map((r) => ({ name: r.key, value: r.value }));
  const problem = propertiesProblem(ns, plain);
  const input = propertiesInput(ns, plain);
  const save = async () => {
    setTried(true);
    if (problem) return;
    setPending(true);
    setFailed(null);
    try {
      await callKindOp(USERS, "PutAccountProperties", input);
      refresh();
      onOpenChange(false);
    } catch (e) {
      setFailed(e);
    } finally {
      setPending(false);
    }
  };
  return (
    <SectionEdit
      open
      onOpenChange={onOpenChange}
      title={namespace ? `Edit ${namespace}` : "Add account properties"}
      description="A property is a namespace and a name with a value. One save puts properties into one namespace: a name that is there already gets the new value."
      request={{ service: "iam", operation: "PutAccountProperties", input }}
      onSave={() => void save()}
      pending={pending}
      error={failed}
      disabled={tried && problem !== null}
      disabledWhy={problem}
      testId="properties-edit"
    >
      <Field label="Namespace" error={tried && problem?.includes("namespace") ? problem : undefined} help={groups.length > 0 ? <>The account has {groups.map((g, i) => <span key={g.namespace}>{i > 0 ? ", " : ""}<span className="font-mono">{g.namespace}</span></span>)}.</> : "For example billing or security."} testId="field-namespace">
        {(id) => <Input id={id} value={ns} onChange={(e) => setNs(e.target.value)} readOnly={namespace !== ""} autoComplete="off" spellCheck={false} className="bg-card font-mono" data-testid="properties-namespace" />}
      </Field>
      <KeyValueEditor rows={rows} onChange={setRows} keyLabel="Name" valueLabel="Value" fieldLabels addLabel="Add property" removeIcon="x" showErrors={tried} testId="properties-rows" />
      {tried && problem && !problem.includes("namespace") && <p className="text-[13px] text-bad" role="alert">{problem}</p>}
      <Note>IAM has no call that removes a property: <b>taking a row away here leaves that property in the account</b>.</Note>
    </SectionEdit>
  );
}
