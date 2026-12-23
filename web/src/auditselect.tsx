// The dropdown of the audit log and the activity pages is the shared one (select.tsx): the same props
// as before, so that the pages need no change. A choice in a toolbar is a filter; one in a sentence
// (the hour of a range) has its label read and not drawn.
import { FilterSelect, Select } from "./select";

export interface SelectOption {
  value: string;
  label: string;
  description?: string;
  count?: number;
  /** Options that follow each other with the same group are listed under its heading. */
  group?: string;
}

interface Common {
  label: string;
  options: SelectOption[];
  searchable?: boolean;
  /** What the button says when nothing is chosen. */
  placeholder?: string;
  /** The label is read by screen readers and not drawn: for a control that sits in a sentence. */
  hideLabel?: boolean;
  compact?: boolean;
  className?: string;
  disabled?: boolean;
}

export type AuditSelectProps = Common &
  ({ multiple?: false; value: string; onChange: (value: string) => void }
    | { multiple: true; value: string[]; onChange: (value: string[]) => void });

export function AuditSelect(props: AuditSelectProps) {
  const { label, options, searchable, placeholder, hideLabel, compact, disabled } = props;
  if (props.multiple) {
    return <FilterSelect multiple label={label} options={options} searchable={searchable} placeholder={placeholder} disabled={disabled} value={props.value} onChange={props.onChange} />;
  }
  // A choice that is not in a sentence is a filter of the toolbar; the first option, "all", is its empty value.
  if (!hideLabel && !compact) {
    return <Select label={label} options={options} searchable={searchable} placeholder={placeholder} disabled={disabled} value={props.value} onChange={props.onChange} variant="chip" size="sm" />;
  }
  return <Select aria-label={label} options={options} searchable={searchable} placeholder={placeholder} disabled={disabled} value={props.value} onChange={props.onChange} size="sm" variant="chip" plain />;
}
