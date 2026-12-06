cmake_minimum_required(VERSION 3.25)
project(TomVst3 LANGUAGES C CXX OBJCXX)
set(SDK_ROOT "${VST3_SDK}")
list(APPEND CMAKE_MODULE_PATH "${SDK_ROOT}/cmake/modules")
include(SMTG_VST3_SDK)
smtg_setup_platform_toolset()
smtg_create_lib_base_target()
smtg_create_pluginterfaces_target()

set(vstsrc "${SDK_ROOT}/public.sdk/source")
add_executable(tom-vst3-worker worker.cpp
  "${vstsrc}/common/memorystream.cpp"
  "${vstsrc}/common/commoniids.cpp"
  "${vstsrc}/common/threadchecker_mac.mm"
  "${vstsrc}/common/commonstringconvert.cpp"
  "${vstsrc}/vst/vstinitiids.cpp"
  "${vstsrc}/vst/utility/stringconvert.cpp"
  "${vstsrc}/vst/hosting/module_mac.mm"
  "${vstsrc}/vst/hosting/module.cpp"
  "${vstsrc}/vst/hosting/plugprovider.cpp"
  "${vstsrc}/vst/hosting/hostclasses.cpp"
  "${vstsrc}/vst/hosting/connectionproxy.cpp"
  "${vstsrc}/vst/hosting/pluginterfacesupport.cpp"
  "${vstsrc}/vst/hosting/parameterchanges.cpp")
target_include_directories(tom-vst3-worker PRIVATE "${SDK_ROOT}")
target_compile_features(tom-vst3-worker PRIVATE cxx_std_20)
target_compile_options(tom-vst3-worker PRIVATE "$<$<COMPILE_LANGUAGE:OBJCXX>:-fobjc-arc>")
target_link_libraries(tom-vst3-worker PRIVATE base pluginterfaces "-framework Foundation" "-framework CoreFoundation" "-framework AppKit")

