// M15 conditional formatting: importing this module registers the format-rule cell decorator. The
// shell imports it once and mounts `FormatHost`.

import { registerFormatDecorator } from "../../grid/formatStyles";

registerFormatDecorator();

export { FormatHost } from "./FormatHost";
export { formatServices, loadStyles } from "./actions";
export { formatUi } from "./state";
