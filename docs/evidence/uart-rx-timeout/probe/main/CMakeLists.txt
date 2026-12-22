idf_component_register(SRCS "main.c" PRIV_REQUIRES esp_driver_uart esp_hw_support esp_rom hal soc)
if(PROBE_REFTICK)
  target_compile_definitions(${COMPONENT_LIB} PRIVATE PROBE_REFTICK)
endif()
