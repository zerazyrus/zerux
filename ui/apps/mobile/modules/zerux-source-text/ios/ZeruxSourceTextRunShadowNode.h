#pragma once

#include <react/renderer/components/ZeruxSourceTextSpec/EventEmitters.h>
#include <react/renderer/components/ZeruxSourceTextSpec/Props.h>
#include <react/renderer/components/ZeruxSourceTextSpec/States.h>
#include <react/renderer/components/view/ConcreteViewShadowNode.h>

namespace facebook::react {
extern const char ZeruxSourceTextRunComponentName[];

using ZeruxSourceTextRunShadowNode =
    ConcreteViewShadowNode<ZeruxSourceTextRunComponentName, ZeruxSourceTextRunProps,
                           ZeruxSourceTextRunEventEmitter, ZeruxSourceTextRunState>;
} // namespace facebook::react
