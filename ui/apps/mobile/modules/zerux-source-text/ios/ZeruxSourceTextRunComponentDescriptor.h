#pragma once

#include "ZeruxSourceTextRunShadowNode.h"

#include <react/renderer/componentregistry/ComponentDescriptorProviderRegistry.h>
#include <react/renderer/core/ConcreteComponentDescriptor.h>

namespace facebook::react {
using ZeruxSourceTextRunComponentDescriptor =
    ConcreteComponentDescriptor<ZeruxSourceTextRunShadowNode>;

void ZeruxSourceTextRunSpec_registerComponentDescriptorsFromCodegen(
    std::shared_ptr<const ComponentDescriptorProviderRegistry> registry);
} // namespace facebook::react
