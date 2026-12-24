import { makeSecretProviderDefinitionRegistry } from "@zerux/secret-provider-core/shared/definition";
import * as OnePassword from "@zerux/secret-provider-onepassword/shared/definition";

export const builtInSecretProviderDefinitions = makeSecretProviderDefinitionRegistry([
  OnePassword.definition,
]);
