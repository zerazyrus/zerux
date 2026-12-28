#pragma once

#include "HybridZeruxHighlightsSpec.hpp"

namespace margelo::nitro::zeruxhighlights {

class HybridZeruxHighlights : public HybridZeruxHighlightsSpec {
public:
  HybridZeruxHighlights() : HybridObject(TAG) {}

  std::optional<std::shared_ptr<ArrayBuffer>> tokenize(SourceText source,
                                                       double language) override;
};

} // namespace margelo::nitro::zeruxhighlights
