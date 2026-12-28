#import "ZeruxSourceTextRun.h"
#import <React/RCTFabricComponentsPlugins.h>
#import "ZeruxSourceTextRunComponentDescriptor.h"
#import <react/renderer/components/ZeruxSourceTextSpec/Props.h>
#import <react/renderer/components/ZeruxSourceTextSpec/RCTComponentViewHelpers.h>

using namespace facebook::react;

@interface ZeruxSourceTextRun () <RCTZeruxSourceTextRunViewProtocol>

@end

@implementation ZeruxSourceTextRun {
  NSString *_text;
}

+ (ComponentDescriptorProvider)componentDescriptorProvider {
  return concreteComponentDescriptorProvider<
      ZeruxSourceTextRunComponentDescriptor>();
}

- (instancetype)initWithFrame:(CGRect)frame {
  if (self = [super initWithFrame:frame]) {
    static const auto defaultProps =
        std::make_shared<const ZeruxSourceTextRunProps>();
    _props = defaultProps;
  }
  return self;
}

- (void)updateProps:(Props::Shared const &)props
           oldProps:(Props::Shared const &)oldProps {
  const auto &oldViewProps =
      *std::static_pointer_cast<ZeruxSourceTextRunProps const>(_props);
  const auto &newViewProps =
      *std::static_pointer_cast<ZeruxSourceTextRunProps const>(props);

  if (newViewProps.text != oldViewProps.text) {
    NSString *text = [NSString stringWithUTF8String:newViewProps.text.c_str()];
    _text = text;
  }

  [super updateProps:props oldProps:oldProps];
}

+ (BOOL)shouldBeRecycled {
  return NO;
}

Class<RCTComponentViewProtocol> ZeruxSourceTextRunCls(void) {
  return ZeruxSourceTextRun.class;
}

@end
