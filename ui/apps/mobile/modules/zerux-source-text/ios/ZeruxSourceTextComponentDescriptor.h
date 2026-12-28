#pragma once

#include "ZeruxSourceTextShadowNode.h"

#include <react/renderer/componentregistry/ComponentDescriptorProviderRegistry.h>
#include <react/renderer/core/ConcreteComponentDescriptor.h>

namespace facebook::react {
using ZeruxSourceTextComponentDescriptor =
    ConcreteComponentDescriptor<ZeruxSourceTextShadowNode>;

void ZeruxSourceTextSpec_registerComponentDescriptorsFromCodegen(
    std::shared_ptr<const ComponentDescriptorProviderRegistry> registry);
} // namespace facebook::react
