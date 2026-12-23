// The dropdowns of the Jenkins pages are the shared ones (select.tsx): a filter in a toolbar for a
// choice of several, a field for one. The props are kept so that the pages do not care.
import { FilterSelect, Select } from "./select";

export interface SelectOption { value: string; label: string; description?: string; count?: number }

type Props = {
  label: string; options: SelectOption[]; searchable?: boolean; placeholder?: string; className?: string;
} & (
  | { multiple?: false; value: string; onChange: (value: string) => void }
  | { multiple: true; value: string[]; onChange: (value: string[]) => void }
);

export function MigrateSelect(props: Props) {
  const { label, options, searchable, placeholder } = props;
  return props.multiple
    ? <FilterSelect multiple label={label} options={options} searchable={searchable} placeholder={placeholder} value={props.value} onChange={props.onChange} />
    : <Select label={label} options={options} searchable={searchable} placeholder={placeholder} value={props.value} onChange={props.onChange} size="sm" />;
}
